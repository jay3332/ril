//! Finds and writes codes, and uses these to write everything else.

use super::{
    histogram::{
        add_token, code_ranges, log2, split_value, value_bits, Costs, Histogram, ALPHA, BLUE,
        CACHE, DISTANCE, GREEN, LENGTH, RED,
    },
    matches::Token,
    Rgba,
};
use crate::codec::{
    bits::BitWriter,
    huffman::{assign_codes, code_lengths},
    webp::lossless::LENGTH_ORDER,
};

/// Short enough for all 4 values of a pixel to be written at once.
const MAX_BITS: usize = 14;

/// Which codes are used by different parts of an image.
pub struct Groups {
    pub histograms: Vec<Histogram>,
    /// The group of each block.
    pub blocks: Vec<u8>,
    block_bits: u32,
}

impl Groups {
    /// Finds groups for blocks of the given size, or uses the same codes for the entire image. This is faster
    /// if these are only needed to guess what the costs of everything are going to be.
    pub fn new(
        pixels: &[Rgba],
        width: usize,
        tokens: &[Token],
        cache_bits: u32,
        block_bits: Option<u32>,
        is_guess: bool,
    ) -> Self {
        if let Some(bits) = block_bits {
            return find_groups(pixels, width, tokens, cache_bits, bits, is_guess);
        }
        let mut histogram = Histogram::new(cache_bits);
        let mut position = 0;
        for &token in tokens {
            histogram.add(token, pixels[position]);
            position += token.len();
        }
        Self {
            histograms: vec![histogram],
            blocks: Vec::new(),
            block_bits: 0,
        }
    }

    /// Returns how many bits everything needs in each group.
    pub fn costs(&self, is_guess: bool) -> Vec<Costs> {
        let histograms = self.histograms.iter();
        let costs = histograms.map(|histogram| Costs::new(histogram, is_guess));
        costs.collect()
    }

    /// Returns the group of the pixel at the given location.
    #[inline(always)]
    pub fn get(&self, x: usize, y: usize, width: usize) -> usize {
        if self.histograms.len() == 1 {
            return 0;
        }
        let blocks_per_row = width.div_ceil(1 << self.block_bits);
        self.blocks[(y >> self.block_bits) * blocks_per_row + (x >> self.block_bits)] as usize
    }

    /// Writes all codes and tokens.
    pub fn write(&self, writer: &mut BitWriter, pixels: &[Rgba], width: usize, tokens: &[Token]) {
        let codes = self.histograms.iter().map(|histogram| {
            let mut codes = vec![0; histogram.counts.len()];
            for range in code_ranges(codes.len()) {
                write_code(writer, &histogram.counts[range.clone()], &mut codes[range]);
            }
            codes
        });
        let codes = codes.collect::<Vec<_>>();
        if codes.len() == 1 {
            write_tokens(writer, pixels, tokens, |_| &codes[0]);
        } else {
            let (mut x, mut y, mut last) = (0, 0, 0);
            write_tokens(writer, pixels, tokens, |position| {
                // Positions only ever increase, so there is no need for a division
                x += position - last;
                last = position;
                while x >= width {
                    x -= width;
                    y += 1;
                }
                &codes[self.get(x, y, width)]
            });
        }
    }
}

#[inline(always)]
fn write_tokens<'a>(
    writer: &mut BitWriter,
    pixels: &[Rgba],
    tokens: &[Token],
    mut get_codes: impl FnMut(usize) -> &'a Vec<u32>,
) {
    let mut position = 0;
    for &token in tokens {
        let codes = &get_codes(position)[..];
        let get = |index: usize| (u64::from(codes[index] & 0xFFFF), codes[index] >> 16);
        match token {
            Token::Literal => {
                let [r, g, b, a] = pixels[position].map(usize::from);
                let codes: &[u32; CACHE] = codes.first_chunk().unwrap();
                let get = |index: usize| (u64::from(codes[index] & 0xFFFF), codes[index] >> 16);
                let ((g, g_len), (r, r_len)) = (get(GREEN + g), get(RED + r));
                let ((b, b_len), (a, a_len)) = (get(BLUE + b), get(ALPHA + a));
                let (first, first_len) = (g | r << g_len, g_len + r_len);
                let (second, second_len) = (b | a << b_len, b_len + a_len);
                writer.write(first | second << first_len, first_len + second_len);
            }
            Token::Cached(index) => {
                let (code, len) = get(CACHE + index as usize);
                writer.write(code, len);
            }
            Token::Copy { len, distance } => {
                for (start, value) in [(LENGTH, len.into()), (DISTANCE, distance)] {
                    let (symbol, extra, extra_bits) = split_value(value);
                    let (code, len) = get(start + symbol);
                    writer.write(code | u64::from(extra) << len, len + extra_bits);
                }
            }
        }
        position += token.len();
    }
}

/// Writes how long the code of each symbol is, and returns the codes with their lengths in the upper bits.
pub fn write_code(writer: &mut BitWriter, counts: &[u32], out: &mut [u32]) {
    let mut used = counts.iter().enumerate().filter(|(_, count)| **count > 0);
    let (first, second) = (used.next(), used.next());
    let has_more = used.next().is_some();
    let first = first.map_or(0, |(symbol, _)| symbol);
    let last = second.map_or(first, |(symbol, _)| symbol);
    if !has_more && last < 256 {
        let is_long = u64::from(first > 1);
        writer.write(1 | u64::from(second.is_some()) << 1 | is_long << 2, 3);
        writer.write(first as u64, if first > 1 { 8 } else { 1 });
        // Nothing has to be stored at all if there only is a single symbol
        if second.is_some() {
            writer.write(last as u64, 8);
            out[first] = 1 << 16;
            out[last] = 1 << 16 | 1;
        }
        return;
    }

    let mut lengths = vec![0; counts.len()];
    code_lengths(counts, MAX_BITS, &mut lengths);
    write_lengths(writer, &lengths);
    if second.is_some() {
        let mut codes = vec![0; counts.len()];
        assign_codes(&lengths, &mut codes);
        for ((out, code), len) in out.iter_mut().zip(codes).zip(lengths) {
            *out = u32::from(code) | u32::from(len) << 16;
        }
    }
}

fn write_lengths(writer: &mut BitWriter, lengths: &[u8]) {
    // The symbols, and the additional bits of each one
    let mut symbols = Vec::with_capacity(lengths.len());
    let mut rest = lengths;
    let mut previous = 8;
    while let Some(&len) = rest.first() {
        let mut run = rest.iter().take_while(|&&other| other == len).count();
        rest = &rest[run..];
        if len != 0 && len != previous {
            symbols.push((len, 0, 0));
            previous = len;
            run -= 1;
        }
        while run >= 3 {
            let (symbol, min, max, bits) = match (len, run) {
                (0, 11..) => (18, 11, 138, 7),
                (0, _) => (17, 3, 10, 3),
                _ => (16, 3, 6, 2),
            };
            let count = run.min(max);
            symbols.push((symbol, (count - min) as u64, bits));
            run -= count;
        }
        symbols.extend((0..run).map(|_| (len, 0, 0)));
    }

    // Zeros at the end do not have to be stored, but the number of symbols does if there are any
    let is_zero = |&(symbol, ..): &(u8, u64, u32)| matches!(symbol, 0 | 17 | 18);
    let trailing = symbols.iter().rev().take_while(|s| is_zero(s)).count();
    let trailing_bits = symbols[symbols.len() - trailing..].iter();
    let trailing_bits = trailing_bits.map(|(_, _, bits)| bits + 3).sum::<u32>();
    let is_cut_off = trailing_bits > 12 && symbols.len() - trailing >= 2;
    if is_cut_off {
        symbols.truncate(symbols.len() - trailing);
    }

    let mut counts = [0; 19];
    for (symbol, ..) in &symbols {
        counts[*symbol as usize] += 1;
    }
    let (mut code_lens, mut codes) = ([0; 19], [0; 19]);
    code_lengths(&counts, 7, &mut code_lens);
    assign_codes(&code_lens, &mut codes);

    let last = LENGTH_ORDER
        .iter()
        .rposition(|&symbol| code_lens[symbol as usize] > 0);
    let count = last.map_or(4, |last| (last + 1).max(4));
    writer.write((count as u64 - 4) << 1, 5);
    for &symbol in &LENGTH_ORDER[..count] {
        writer.write(u64::from(code_lens[symbol as usize]), 3);
    }
    if code_lens.iter().filter(|&&len| len > 0).count() == 1 {
        code_lens = [0; 19];
        codes = [0; 19];
    }

    writer.write(u64::from(is_cut_off), 1);
    if is_cut_off {
        let value = symbols.len() as u64 - 2;
        let bits = (64 - value.leading_zeros()).max(1).div_ceil(2) * 2;
        writer.write(u64::from(bits - 2) / 2, 3);
        writer.write(value, bits);
    }
    for (symbol, extra, extra_bits) in symbols {
        let symbol = symbol as usize;
        writer.write(u64::from(codes[symbol]), u32::from(code_lens[symbol]));
        writer.write(extra, extra_bits);
    }
}

/// How often everything is used in each block, without anything that is not used at all.
#[derive(Default)]
struct Blocks {
    counts: Vec<(u16, u16)>,
    /// Where the counts of each block end.
    ends: Vec<usize>,
}

impl Blocks {
    #[allow(
        clippy::missing_const_for_fn,
        reason = "this is not possible with the oldest supported version"
    )]
    fn len(&self) -> usize {
        self.ends.len()
    }

    #[inline(always)]
    fn iter(&self) -> impl Iterator<Item = &[(u16, u16)]> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let block = &self.counts[start..end];
            start = end;
            block
        })
    }

    fn push(&mut self, counts: &[u32]) {
        const LANES: usize = 16;

        for (i, chunk) in counts.chunks(LANES).enumerate() {
            // Almost everything is not used by a single block
            if chunk.iter().fold(0, |all, count| all | count) == 0 {
                continue;
            }
            for (j, &count) in chunk.iter().enumerate() {
                if count > 0 {
                    let count = count.min(u16::MAX.into()) as u16;
                    self.counts.push(((i * LANES + j) as u16, count));
                }
            }
        }
        self.ends.push(self.counts.len());
    }
}

/// Splits an image into blocks, and finds ones that can share the same codes.
fn find_groups(
    pixels: &[Rgba],
    width: usize,
    tokens: &[Token],
    cache_bits: u32,
    block_bits: u32,
    is_guess: bool,
) -> Groups {
    let blocks = count_blocks(pixels, width, tokens, cache_bits, block_bits);
    let mut assigned = classify(&blocks);
    let mut histograms = collect(&blocks, &assigned, cache_bits);
    for _ in 0..if is_guess { 0 } else { 2 } {
        reassign(&blocks, &histograms, &mut assigned);
        histograms = collect(&blocks, &assigned, cache_bits);
    }
    merge_groups(&mut histograms);
    for _ in 0..2 {
        reassign(&blocks, &histograms, &mut assigned);
        histograms = collect(&blocks, &assigned, cache_bits);
    }

    // Groups that are not used by anything would still have to be stored
    let mut indices = vec![0; histograms.len()];
    let mut count = 0;
    let mut is_used = vec![false; histograms.len()];
    for &group in &assigned {
        is_used[group as usize] = true;
    }
    for (index, &is_used) in indices.iter_mut().zip(&is_used) {
        *index = count;
        count += u8::from(is_used);
    }
    let mut keep = is_used.iter();
    histograms.retain(|_| keep.next() == Some(&true));
    for group in &mut assigned {
        *group = indices[*group as usize];
    }
    Groups {
        histograms,
        blocks: assigned,
        block_bits,
    }
}

fn count_blocks(
    pixels: &[Rgba],
    width: usize,
    tokens: &[Token],
    cache_bits: u32,
    block_bits: u32,
) -> Blocks {
    let len = Histogram::new(cache_bits).counts.len();
    let height = pixels.len() / width;
    let blocks_per_row = width.div_ceil(1 << block_bits);
    let mut blocks = Blocks::default();
    // Only a single row of blocks is needed at a time
    let mut counts = vec![0_u32; len * blocks_per_row];
    let mut flush = |counts: &mut [u32]| {
        for counts in counts.chunks_exact(len) {
            blocks.push(counts);
        }
        counts.fill(0);
    };
    let (mut x, mut y) = (0, 0);
    let mut position = 0;
    for &token in tokens {
        while x >= width {
            x -= width;
            y += 1;
            if y % (1 << block_bits) == 0 {
                flush(&mut counts);
            }
        }
        let start = (x >> block_bits) * len;
        add_token(&mut counts[start..start + len], token, pixels[position]);
        x += token.len();
        position += token.len();
    }
    // Matches at the end could have skipped entire rows
    while y < height {
        y += 1;
        if y % (1 << block_bits) == 0 || y == height {
            flush(&mut counts);
        }
    }
    blocks
}

/// Creates groups of blocks that need a similar amount of bits for each channel.
fn classify(blocks: &Blocks) -> Vec<u8> {
    // There should be enough blocks for each of the combinations
    let level_count = ((blocks.len() as f32 / 8.0).cbrt() as usize).clamp(1, 4);

    let costs = blocks.iter().map(|block| {
        // This order is the same as the one of the values
        let (mut sums, mut totals) = ([0.0; 5], [0.0; 5]);
        for &(value, count) in block {
            let code = match value as usize {
                BLUE..ALPHA => 1,
                ALPHA..DISTANCE => 2,
                DISTANCE..GREEN => 3,
                GREEN.. => 4,
                _ => 0,
            };
            let count = f32::from(count);
            sums[code] += count * log2(count);
            totals[code] += count;
        }
        let bits: [f32; 5] =
            std::array::from_fn(|i| totals[i] * log2(totals[i].max(1.0)) - sums[i]);
        [bits[0], bits[1], bits[4]]
    });
    let costs = costs.collect::<Vec<_>>();
    // Use levels that are used equally often, as most images have a few blocks that are very different
    let mut levels = vec![0; blocks.len()];
    let mut order = (0..blocks.len()).collect::<Vec<_>>();
    #[allow(
        clippy::needless_range_loop,
        reason = "this is not the index of the outer one"
    )]
    for channel in 0..3 {
        order.sort_unstable_by(|&a, &b| costs[a][channel].total_cmp(&costs[b][channel]));
        for (i, &block) in order.iter().enumerate() {
            levels[block] =
                levels[block] * level_count as u8 + (i * level_count / blocks.len()) as u8;
        }
    }
    levels
}

fn collect(blocks: &Blocks, assigned: &[u8], cache_bits: u32) -> Vec<Histogram> {
    let count = assigned
        .iter()
        .copied()
        .max()
        .map_or(1, |max| max as usize + 1);
    let mut histograms = vec![Histogram::new(cache_bits); count];
    for (block, &group) in blocks.iter().zip(assigned) {
        let counts = &mut histograms[group as usize].counts;
        for &(value, count) in block {
            counts[value as usize] += u32::from(count);
        }
    }
    histograms
}

multiversion! {
/// Moves every block to the group that needs the least amount of bits for it.
fn reassign(blocks: &Blocks, histograms: &[Histogram], assigned: &mut [u8]) {
    const LANES: usize = 8;

    let len = histograms[0].counts.len();
    // The bits that every group needs for a value are next to each other, so that all groups can be
    // evaluated at the same time
    let stride = histograms.len().next_multiple_of(LANES);
    let mut costs = vec![0.0_f32; len * stride];
    for (group, histogram) in histograms.iter().enumerate() {
        for range in code_ranges(len) {
            let counts = &histogram.counts[range.clone()];
            // Groups should not seem to be good only because there is almost nothing in them
            let get_bits = value_bits(counts, 64, 0.2);
            for (value, &count) in range.zip(counts) {
                costs[value * stride + group] = get_bits(count);
            }
        }
    }

    let mut sums = vec![0.0_f32; stride];
    let mut previous = 0;
    for (block, group) in blocks.iter().zip(assigned) {
        if block.is_empty() {
            // It does not matter what this is, so make sure that storing it is easy
            *group = previous;
            continue;
        }
        sums.fill(0.0);
        for &(value, count) in block {
            let count = f32::from(count);
            let costs = &costs[value as usize * stride..][..stride];
            for (sums, costs) in sums.chunks_exact_mut(LANES).zip(costs.chunks_exact(LANES)) {
                for (sum, cost) in sums.iter_mut().zip(costs) {
                    *sum += cost * count;
                }
            }
        }
        // Repeating the last group is smaller
        sums[previous as usize] -= 2.0;
        let sums = sums[..histograms.len()].iter().enumerate();
        let best = sums.min_by(|a, b| a.1.total_cmp(b.1));
        *group = best.map_or(0, |(i, _)| i as u8);
        previous = *group;
    }
}
}

/// Merges groups for as long as that makes everything smaller.
fn merge_groups(histograms: &mut Vec<Histogram>) {
    histograms.retain(|histogram| histogram.counts.iter().any(|&count| count > 0));
    let mut costs = histograms.iter().map(Histogram::cost).collect::<Vec<_>>();
    // How many bits are saved for each pair, where the first group always is the one that comes later
    let mut saved = Vec::new();
    for i in 0..histograms.len() {
        for j in 0..i {
            let cost = histograms[i].cost_with(&histograms[j]);
            saved.push((costs[i] + costs[j] - cost, i, j));
        }
    }
    let mut is_merged = vec![false; histograms.len()];
    while let Some(&(difference, i, j)) = saved.iter().max_by(|a, b| a.0.total_cmp(&b.0)) {
        if difference <= 0.0 {
            break;
        }
        let other = std::mem::take(&mut histograms[i].counts);
        histograms[j].merge(&Histogram { counts: other });
        costs[j] = histograms[j].cost();
        is_merged[i] = true;
        saved.retain(|&(_, a, b)| a != i && b != i);
        for (difference, a, b) in &mut saved {
            if *a == j || *b == j {
                let cost = histograms[*a].cost_with(&histograms[*b]);
                *difference = costs[*a] + costs[*b] - cost;
            }
        }
    }
    let mut keep = is_merged.iter();
    histograms.retain(|_| keep.next() == Some(&false));
}
