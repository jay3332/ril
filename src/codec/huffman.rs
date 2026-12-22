//! Creates length-limited canonical Huffman codes.

/// Calculates how many bits the code of each symbol should have, where symbols that are never used have
/// none. No code is longer than `max_length`.
///
/// If there is only a single symbol, its code has one bit.
pub fn code_lengths(frequencies: &[u32], max_length: usize, lengths: &mut [u8]) {
    debug_assert!(frequencies.len() <= 1 << max_length && max_length < 32);
    lengths.fill(0);

    let mut symbols = frequencies
        .iter()
        .enumerate()
        .filter(|(_, &frequency)| frequency > 0)
        .map(|(symbol, &frequency)| (frequency, symbol as u16))
        .collect::<Vec<_>>();
    if symbols.len() < 2 {
        if let Some((_, symbol)) = symbols.first() {
            lengths[*symbol as usize] = 1;
        }
        return;
    }
    symbols.sort_unstable();

    // Nodes are created in the order of their frequency, so there is no need for a heap: the smallest
    // nodes are always at the start of either the leaves, or of the nodes that were created
    let count = symbols.len();
    let mut nodes = vec![0_u64; count - 1];
    let mut parents = vec![0_usize; count * 2 - 1];
    let (mut leaf, mut node) = (0, 0);
    for created in 0..count - 1 {
        for _ in 0..2 {
            let is_leaf =
                leaf < count && (node >= created || u64::from(symbols[leaf].0) <= nodes[node]);
            if is_leaf {
                nodes[created] += u64::from(symbols[leaf].0);
                parents[leaf] = created + count;
                leaf += 1;
            } else {
                nodes[created] += nodes[node];
                parents[node + count] = created + count;
                node += 1;
            }
        }
    }

    // How many codes there are of each length. Everything that is too long is cut off.
    let mut counts = [0_u32; 32];
    let mut depths = vec![0_u8; count * 2 - 1];
    for i in (0..count * 2 - 2).rev() {
        depths[i] = depths[parents[i]].saturating_add(1);
        if i < count {
            counts[(depths[i] as usize).min(max_length)] += 1;
        }
    }

    // That could have resulted in too many short codes, so make others longer until there is enough space
    let mut total: u64 = (1..=max_length)
        .map(|length| u64::from(counts[length]) << (max_length - length))
        .sum();
    while total > 1 << max_length {
        counts[max_length] -= 1;
        for length in (1..max_length).rev() {
            if counts[length] > 0 {
                counts[length] -= 1;
                counts[length + 1] += 2;
                break;
            }
        }
        total -= 1;
    }

    // The rarest symbols come first, which should have the longest codes
    let mut symbols = symbols.iter();
    for length in (1..=max_length).rev() {
        for (_, symbol) in symbols.by_ref().take(counts[length] as usize) {
            lengths[*symbol as usize] = length as u8;
        }
    }
}

/// Assigns a code to each symbol based on their lengths. The bits are reversed, since codes start with their
/// most significant bit but are written from the least significant one.
pub fn assign_codes(lengths: &[u8], codes: &mut [u16]) {
    let mut next = first_codes(lengths);
    for (&length, code) in lengths.iter().zip(codes) {
        if length > 0 {
            let value = next[length as usize];
            next[length as usize] += 1;
            *code = ((value as u16).reverse_bits()) >> (16 - length);
        }
    }
}

/// Returns the first code of each length, which can be up to 15 bits long.
fn first_codes(lengths: &[u8]) -> [u32; 16] {
    let mut counts = [0; 16];
    for &length in lengths {
        counts[length as usize] += 1;
    }
    counts[0] = 0;

    let mut next = [0; 16];
    for length in 1..16 {
        next[length] = (next[length - 1] + counts[length - 1]) << 1;
    }
    next
}

/// Whether the given lengths of up to 15 result in codes that are used up completely, `None` if there are too
/// many of them.
pub fn is_complete(lengths: &[u8]) -> Option<bool> {
    let used: u32 = lengths
        .iter()
        .filter(|&&length| length > 0)
        .map(|&length| 1 << (15 - length))
        .sum();
    (used <= 1 << 15).then_some(used == 1 << 15)
}

/// Calls the function with every symbol, its length, and its reversed code.
pub fn for_each_code(lengths: &[u8], mut f: impl FnMut(usize, u32, u32)) {
    let mut next = first_codes(lengths);
    for (symbol, &length) in lengths.iter().enumerate() {
        if length > 0 {
            let code = next[length as usize] as u16;
            next[length as usize] += 1;
            f(
                symbol,
                length as u32,
                (code.reverse_bits() >> (16 - length)) as u32,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lengths_are_limited() {
        // Fibonacci numbers result in the longest codes possible
        let mut frequencies = vec![1, 1];
        while frequencies.len() < 40 {
            frequencies
                .push(frequencies[frequencies.len() - 1] + frequencies[frequencies.len() - 2]);
        }
        for max in 6..=15 {
            let mut lengths = vec![0; 40];
            code_lengths(&frequencies, max, &mut lengths);
            assert_eq!(*lengths.iter().max().unwrap() as usize, max);
            assert_eq!(is_complete(&lengths), Some(true));
            assert!(lengths.windows(2).all(|l| l[0] >= l[1]));
        }
    }

    #[test]
    fn test_few_symbols() {
        let mut lengths = [9; 4];
        code_lengths(&[0, 0, 0, 0], 15, &mut lengths);
        assert_eq!(lengths, [0; 4]);
        code_lengths(&[0, 5, 0, 0], 15, &mut lengths);
        assert_eq!(lengths, [0, 1, 0, 0]);
        code_lengths(&[0, 5, 0, 9], 15, &mut lengths);
        assert_eq!(lengths, [0, 1, 0, 1]);
    }
}
