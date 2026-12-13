//! The square code a host shows a phone's camera: a QR code (ISO/IEC 18004) of one pairing link,
//! in byte mode at error correction level L, version 1 to 10, under the mask the penalty picks.

/// Error correction codewords in each block, and how many blocks, at level L for versions 1–10.
const EC_PER_BLOCK: [usize; 10] = [7, 10, 15, 20, 26, 18, 20, 24, 30, 18];
const BLOCKS: [usize; 10] = [1, 1, 1, 1, 1, 2, 2, 2, 2, 4];
/// Level L's two format bits.
const LEVEL_L: u32 = 0b01;

struct Grid {
    size: usize,
    dark: Vec<bool>,
    fixed: Vec<bool>,
}

impl Grid {
    fn at(&self, x: usize, y: usize) -> bool {
        self.dark.get(y * self.size + x).copied().unwrap_or(false)
    }

    fn put(&mut self, x: usize, y: usize, dark: bool) {
        if x < self.size && y < self.size {
            let at = y * self.size + x;
            if let (Some(cell), Some(fixed)) = (self.dark.get_mut(at), self.fixed.get_mut(at)) {
                (*cell, *fixed) = (dark, true);
            }
        }
    }

    /// A square of side `2 * reach + 1` round `(cx, cy)`, dark where `ring` says.
    fn rings(&mut self, (cx, cy): (usize, usize), reach: usize, ring: fn(usize) -> bool) {
        for dy in 0..=2 * reach {
            for dx in 0..=2 * reach {
                let far = dx.abs_diff(reach).max(dy.abs_diff(reach));
                let (x, y) = ((cx + dx).checked_sub(reach), (cy + dy).checked_sub(reach));
                if let (Some(x), Some(y)) = (x, y) {
                    self.put(x, y, ring(far));
                }
            }
        }
    }
}

/// The link as rows of `1` for dark and `0` for light, top first, with no quiet zone.
pub fn rows(text: &str) -> Result<Vec<String>, String> {
    drawn(text, None)
}

/// Under `mask`, or the one the penalty picks; any of the eight reads the same.
fn drawn(text: &str, mask: Option<u32>) -> Result<Vec<String>, String> {
    let bytes = text.as_bytes();
    let version = (1..=EC_PER_BLOCK.len())
        .find(|&version| 4 + count_bits(version) + bytes.len() * 8 <= data_len(version) * 8)
        .ok_or_else(|| {
            let last = EC_PER_BLOCK.len();
            let most = (data_len(last) * 8).saturating_sub(4 + count_bits(last)) / 8;
            format!(
                "the pairing link is {} bytes, past the {most} a square code holds",
                bytes.len()
            )
        })?;
    let mut grid = frame(version);
    place(&mut grid, &codewords(bytes, version));
    let best = || {
        (0..8).min_by_key(|&mask| {
            masked(&mut grid, mask);
            let score = penalty(&grid);
            masked(&mut grid, mask);
            score
        })
    };
    let mask = mask.or_else(best).unwrap_or(0);
    masked(&mut grid, mask);
    let size = grid.size;
    let row = |y| {
        (0..size)
            .map(|x| if grid.at(x, y) { '1' } else { '0' })
            .collect()
    };
    Ok((0..size).map(row).collect())
}

fn count_bits(version: usize) -> usize {
    if version <= 9 { 8 } else { 16 }
}

/// Codewords the version holds in all, by the standard's count of its data modules.
fn total_len(version: usize) -> usize {
    let mut modules = (16 * version + 128) * version + 64;
    if version >= 2 {
        let aligns = version / 7 + 2;
        modules -= (25 * aligns - 10) * aligns - 55;
        if version >= 7 {
            modules -= 36;
        }
    }
    modules / 8
}

fn table(version: usize) -> (usize, usize) {
    let at = version.saturating_sub(1);
    let ec = EC_PER_BLOCK.get(at).copied().unwrap_or(0);
    (ec, BLOCKS.get(at).copied().unwrap_or(1))
}

fn data_len(version: usize) -> usize {
    let (ec, blocks) = table(version);
    total_len(version).saturating_sub(ec * blocks)
}

/// Mode, count, bytes and padding, split into blocks, each followed by its Reed-Solomon
/// remainder, then interleaved a codeword from each block at a time.
fn codewords(bytes: &[u8], version: usize) -> Vec<u8> {
    let capacity = data_len(version) * 8;
    let mut bits = Vec::with_capacity(capacity);
    let mut push = |value: usize, width: usize| {
        bits.extend((0..width).rev().map(|at| (value >> at) & 1 == 1));
    };
    push(0b0100, 4);
    push(bytes.len(), count_bits(version));
    for &byte in bytes {
        push(usize::from(byte), 8);
    }
    let terminator = capacity.saturating_sub(bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, terminator));
    bits.extend(std::iter::repeat_n(false, (8 - bits.len() % 8) % 8));
    let mut data: Vec<u8> = bits
        .chunks(8)
        .map(|byte| {
            byte.iter()
                .fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit))
        })
        .collect();
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if data.len() >= data_len(version) {
            break;
        }
        data.push(pad);
    }
    let (ec, blocks) = table(version);
    let total = total_len(version);
    let short = blocks - total % blocks;
    let short_data = total / blocks - ec;
    let divisor = generator(ec);
    let mut rest = data.as_slice();
    let mut split = Vec::with_capacity(blocks);
    for block in 0..blocks {
        let len = short_data + usize::from(block >= short);
        let (taken, left) = rest.split_at_checked(len).unwrap_or((rest, &[]));
        rest = left;
        split.push((taken.to_vec(), remainder(taken, &divisor)));
    }
    let mut out = Vec::with_capacity(total);
    for at in 0..=short_data {
        out.extend(split.iter().filter_map(|(data, _)| data.get(at)));
    }
    for at in 0..ec {
        out.extend(split.iter().filter_map(|(_, ec)| ec.get(at)));
    }
    out
}

/// Multiplication in GF(2^8) modulo the standard's polynomial `x^8 + x^4 + x^3 + x^2 + 1`.
fn multiply(x: u8, y: u8) -> u8 {
    let mut product = 0u32;
    for at in (0..8).rev() {
        product = (product << 1) ^ ((product >> 7) * 0x11D);
        product ^= ((u32::from(y) >> at) & 1) * u32::from(x);
    }
    u8::try_from(product & 0xFF).unwrap_or(0)
}

/// The generator polynomial of `degree`, highest term dropped, as `(x - 2^0)…(x - 2^(degree-1))`.
fn generator(degree: usize) -> Vec<u8> {
    let mut out = vec![0u8; degree];
    if let Some(last) = out.last_mut() {
        *last = 1;
    }
    let mut root = 1u8;
    for _ in 0..degree {
        for at in 0..degree {
            let next = out.get(at + 1).copied().unwrap_or(0);
            if let Some(term) = out.get_mut(at) {
                *term = multiply(*term, root) ^ next;
            }
        }
        root = multiply(root, 2);
    }
    out
}

fn remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; divisor.len()];
    for &byte in data {
        let factor = byte ^ out.first().copied().unwrap_or(0);
        out.rotate_left(1);
        if let Some(last) = out.last_mut() {
            *last = 0;
        }
        for (term, &by) in out.iter_mut().zip(divisor) {
            *term ^= multiply(by, factor);
        }
    }
    out
}

fn alignments(version: usize, size: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let step = (version * 8 + count * 3 + 5) / (count * 4 - 4) * 2;
    let mut out: Vec<usize> = (0..count - 1).map(|at| size - 7 - at * step).collect();
    out.push(6);
    out.reverse();
    out
}

/// The finder, timing and alignment patterns, the version blocks, and the format areas held.
fn frame(version: usize) -> Grid {
    let size = version * 4 + 17;
    let mut grid = Grid {
        size,
        dark: vec![false; size * size],
        fixed: vec![false; size * size],
    };
    for at in 0..size {
        grid.put(6, at, at % 2 == 0);
        grid.put(at, 6, at % 2 == 0);
    }
    for corner in [(3, 3), (size - 4, 3), (3, size - 4)] {
        grid.rings(corner, 4, |far| far != 2 && far != 4);
    }
    let centres = alignments(version, size);
    let last = centres.len().saturating_sub(1);
    for (i, &x) in centres.iter().enumerate() {
        for (j, &y) in centres.iter().enumerate() {
            let finder = (i == 0 && (j == 0 || j == last)) || (i == last && j == 0);
            if !finder {
                grid.rings((x, y), 2, |far| far != 1);
            }
        }
    }
    format_bits(&mut grid, 0);
    if version >= 7 {
        let mut rem = u32::try_from(version).unwrap_or(0);
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        let bits = (u32::try_from(version).unwrap_or(0) << 12) | rem;
        for at in 0..18 {
            let dark = (bits >> at) & 1 == 1;
            let (a, b) = (size - 11 + at % 3, at / 3);
            grid.put(a, b, dark);
            grid.put(b, a, dark);
        }
    }
    grid
}

/// Level L and `mask` with their BCH bits, in both copies, and the one module always dark.
fn format_bits(grid: &mut Grid, mask: u32) {
    let data = (LEVEL_L << 3) | mask;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    let bits = ((data << 10) | rem) ^ 0x5412;
    let bit = |at: usize| (bits >> at) & 1 == 1;
    let size = grid.size;
    for at in 0..=5 {
        grid.put(8, at, bit(at));
    }
    grid.put(8, 7, bit(6));
    grid.put(8, 8, bit(7));
    grid.put(7, 8, bit(8));
    for at in 9..15 {
        grid.put(14 - at, 8, bit(at));
    }
    for at in 0..8 {
        grid.put(size - 1 - at, 8, bit(at));
    }
    for at in 8..15 {
        grid.put(8, size - 15 + at, bit(at));
    }
    grid.put(8, size - 8, true);
}

/// Codewords in two-column strips from the bottom right, up then down, skipping column six.
fn place(grid: &mut Grid, codewords: &[u8]) {
    let size = grid.size;
    let bits = codewords.len() * 8;
    let mut at = 0usize;
    let mut right = size - 1;
    loop {
        if right == 6 {
            right = 5;
        }
        for step in 0..size {
            for x in [right, right - 1] {
                let upward = (right + 1) & 2 == 0;
                let y = if upward { size - 1 - step } else { step };
                let cell = y * size + x;
                if grid.fixed.get(cell) == Some(&false) && at < bits {
                    let byte = codewords.get(at >> 3).copied().unwrap_or(0);
                    if let Some(dark) = grid.dark.get_mut(cell) {
                        *dark = (byte >> (7 - (at & 7))) & 1 == 1;
                    }
                    at += 1;
                }
            }
        }
        match right.checked_sub(2) {
            Some(next) if next >= 1 => right = next,
            _ => break,
        }
    }
}

/// Flips every data module `mask` covers and writes the format bits for it; a second call undoes it.
fn masked(grid: &mut Grid, mask: u32) {
    let size = grid.size;
    for y in 0..size {
        for x in 0..size {
            let flip = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => (x / 3 + y / 2) % 2 == 0,
                5 => x * y % 2 + x * y % 3 == 0,
                6 => (x * y % 2 + x * y % 3) % 2 == 0,
                _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
            };
            let cell = y * size + x;
            if flip
                && grid.fixed.get(cell) == Some(&false)
                && let Some(dark) = grid.dark.get_mut(cell)
            {
                *dark = !*dark;
            }
        }
    }
    format_bits(grid, mask);
}

/// The standard's four penalties: long runs, 2×2 blocks, finder-like runs, and imbalance.
fn penalty(grid: &Grid) -> usize {
    let size = grid.size;
    let mut score = 0;
    let lines = (0..size).flat_map(|line| {
        let row: Vec<bool> = (0..size).map(|x| grid.at(x, line)).collect();
        let col: Vec<bool> = (0..size).map(|y| grid.at(line, y)).collect();
        [row, col]
    });
    let finder = [true, false, true, true, true, false, true];
    for line in lines {
        for run in line.chunk_by(|a, b| a == b).map(<[bool]>::len) {
            if run >= 5 {
                score += run - 3;
            }
        }
        let padded: Vec<bool> = [false; 4]
            .into_iter()
            .chain(line)
            .chain([false; 4])
            .collect();
        for window in padded.windows(15) {
            let (before, rest) = window.split_at(4);
            let (core, after) = rest.split_at(7);
            if core == finder && (before == [false; 4] || after == [false; 4]) {
                score += 40;
            }
        }
    }
    for y in 1..size {
        for x in 1..size {
            let here = grid.at(x, y);
            if here == grid.at(x - 1, y)
                && here == grid.at(x, y - 1)
                && here == grid.at(x - 1, y - 1)
            {
                score += 3;
            }
        }
    }
    let dark = grid.dark.iter().filter(|&&dark| dark).count();
    let total = size * size;
    score + 10 * ((20 * dark).abs_diff(10 * total) / total.max(1))
}

#[cfg(test)]
mod tests {
    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Dies when a square differs, under the same mask, from what Apple's encoder draws for the
    /// same text, at each version's limit and one past it, version blocks included.
    #[test]
    fn each_square_is_apples_own_under_the_same_mask() -> TestResult {
        let doc: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/square/reference.json"))?;
        for case in doc["cases"].as_array().ok_or("no cases")? {
            let text = case["text"].as_str().ok_or("a case with no text")?;
            let theirs: Vec<String> = serde_json::from_value(case["rows"].clone())?;
            let same = (0..8)
                .filter(|&mask| super::drawn(text, Some(mask)).ok().as_ref() == Some(&theirs))
                .count();
            assert_eq!(same, 1, "{} bytes: {same} masks match", text.len());
        }
        Ok(())
    }

    #[test]
    fn a_link_past_version_ten_is_refused_by_its_length() -> TestResult {
        assert_eq!(super::rows(&"a".repeat(271))?.len(), 57);
        let past = super::rows(&"a".repeat(272))
            .err()
            .ok_or("272 bytes drew")?;
        assert_eq!(
            past,
            "the pairing link is 272 bytes, past the 271 a square code holds"
        );
        Ok(())
    }
}
