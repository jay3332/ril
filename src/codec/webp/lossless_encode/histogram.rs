//! Counts how often everything is used, and estimates how many bits it is going to need.

use super::{
    matches::{Token, SHORT_LEN},
    Rgba,
};
use crate::codec::webp::lossless::{DISTANCE_CODES, LENGTH_CODES};
use std::ops::Range;

pub const RED: usize = 0;
pub const BLUE: usize = 256;
pub const ALPHA: usize = 512;
pub const DISTANCE: usize = 768;
/// This is the last one, as it also has the color cache, for which the size is not always the same.
pub const GREEN: usize = DISTANCE + DISTANCE_CODES;
pub const LENGTH: usize = GREEN + 256;
pub const CACHE: usize = LENGTH + LENGTH_CODES;

/// Returns where the values of each code are, in the order in which they are stored.
pub const fn code_ranges(len: usize) -> [Range<usize>; 5] {
    [
        GREEN..len,
        RED..RED + 256,
        BLUE..BLUE + 256,
        ALPHA..ALPHA + 256,
        DISTANCE..DISTANCE + DISTANCE_CODES,
    ]
}

/// Approximates the logarithm. This has no branches, so many of them can be calculated at once.
#[inline(always)]
pub fn log2(value: f32) -> f32 {
    let bits = value.to_bits();
    let exponent = (bits >> 23) as i32 - 127;
    let x = f32::from_bits(bits & 0x007F_FFFF | 0x3F80_0000);
    // This is exact for powers of two
    let polynomial =
        (((0.045_266_9 * x - 0.374_581) * x + 1.267_385) * x - 2.300_959) * x + 2.804_768;
    exponent as f32 + polynomial * (x - 1.0)
}

/// Returns about how many bits are needed for all values together.
pub fn entropy(counts: &[u32]) -> f32 {
    const LANES: usize = 8;

    let mut sums = [0.0; LANES];
    let mut totals = [0; LANES];
    let mut maxima = [0; LANES];
    let mut chunks = counts.chunks_exact(LANES);
    for chunk in &mut chunks {
        for i in 0..LANES {
            let count = chunk[i] as i32 as f32;
            sums[i] += count * log2(count);
            totals[i] += chunk[i];
            maxima[i] = chunk[i].max(maxima[i]);
        }
    }
    for (i, &count) in chunks.remainder().iter().enumerate() {
        sums[i] += count as f32 * log2(count as f32);
        totals[i] += count;
        maxima[i] = count.max(maxima[i]);
    }
    let total = totals.iter().sum::<u32>();
    let max = maxima.into_iter().max().unwrap_or(0);
    let sum = sums.iter().sum::<f32>();
    let get_bits = |total: f32, sum: f32| (total * log2(total) - sum).max(0.0);
    let rest = total - max;
    if rest == 0 {
        0.0
    } else if max > rest {
        // Every value needs at least one bit, which is more than this one should have
        let (max, rest) = (max as f32, rest as f32);
        max + rest + get_bits(rest, sum - max * log2(max))
    } else {
        get_bits(total as f32, sum)
    }
}

/// Splits a length or distance into its code, the additional bits, and how many of them there are.
#[inline(always)]
pub const fn split_value(value: u32) -> (usize, u32, u32) {
    let value = value - 1;
    if value < 4 {
        return (value as usize, 0, 0);
    }
    let extra_bits = 30 - value.leading_zeros();
    let code = extra_bits * 2 + 2 + (value >> extra_bits & 1);
    (code as usize, value & ((1 << extra_bits) - 1), extra_bits)
}

#[derive(Clone)]
pub struct Histogram {
    pub counts: Vec<u32>,
}

impl Histogram {
    pub fn new(cache_bits: u32) -> Self {
        let cache_len = if cache_bits > 0 { 1 << cache_bits } else { 0 };
        Self {
            counts: vec![0; CACHE + cache_len],
        }
    }

    #[inline(always)]
    pub fn add(&mut self, token: Token, pixel: Rgba) {
        add_token(&mut self.counts, token, pixel);
    }

    pub fn merge(&mut self, other: &Self) {
        for (count, other) in self.counts.iter_mut().zip(&other.counts) {
            *count += other;
        }
    }

    /// Estimates how many bits are needed for all values, and for storing the codes.
    pub fn costs(&self) -> (f32, f32) {
        estimate(&self.counts)
    }

    /// Estimates how many bits are needed in total.
    pub fn cost(&self) -> f32 {
        let (values, header) = self.costs();
        values + header
    }

    /// Same as [`Self::cost`], but for when this is merged with something else.
    pub fn cost_with(&self, other: &Self) -> f32 {
        let mut merged = [0; CACHE + (1 << 11)];
        let merged = &mut merged[..self.counts.len()];
        for ((merged, a), b) in merged.iter_mut().zip(&self.counts).zip(&other.counts) {
            *merged = a + b;
        }
        let (values, header) = estimate(merged);
        values + header
    }
}

fn estimate(counts: &[u32]) -> (f32, f32) {
    let codes = code_ranges(counts.len()).map(|range| &counts[range]);
    let values = codes.iter().map(|counts| entropy(counts)).sum();
    (values, codes.into_iter().map(estimate_header).sum())
}

/// Estimates how many bits the lengths of a code need.
fn estimate_header(counts: &[u32]) -> f32 {
    let used = counts
        .iter()
        .map(|&count| u32::from(count > 0))
        .sum::<u32>();
    if used <= 2 {
        return 4.0 + 8.0 * used as f32;
    }
    let changes = counts
        .windows(2)
        .map(|w| u32::from((w[0] > 0) != (w[1] > 0)));
    let changes = changes.sum::<u32>();
    40.0 + 2.6 * used as f32 + 2.0 * changes as f32
}

#[inline(always)]
pub fn add_token(counts: &mut [u32], token: Token, pixel: Rgba) {
    match token {
        Token::Literal => {
            let [r, g, b, a] = pixel.map(usize::from);
            counts[GREEN + g] += 1;
            counts[RED + r] += 1;
            counts[BLUE + b] += 1;
            counts[ALPHA + a] += 1;
        }
        Token::Cached(index) => counts[CACHE + index as usize] += 1,
        Token::Copy { len, distance } => {
            counts[LENGTH + split_value(len as u32).0] += 1;
            counts[DISTANCE + split_value(distance).0] += 1;
        }
    }
}

/// How many bits everything needs, multiplied by [`Costs::SCALE`].
pub struct Costs {
    values: Vec<u32>,
    /// For lengths, this includes the additional bits.
    lengths: Vec<u32>,
}

impl Costs {
    pub const SCALE: f32 = 256.0;

    /// Finds the costs of everything in a group. The ones of matches can be limited, for when it is not known
    /// yet which of them exist.
    pub fn new(histogram: &Histogram, is_guess: bool) -> Self {
        let mut values = vec![0; histogram.counts.len()];
        for range in code_ranges(values.len()) {
            find_costs(&histogram.counts[range.clone()], &mut values[range]);
        }
        if is_guess {
            for range in [LENGTH..CACHE, DISTANCE..DISTANCE + DISTANCE_CODES] {
                for value in &mut values[range] {
                    *value = (*value).min(7 * Self::SCALE as u32);
                }
            }
        }
        let lengths = (0..=super::matches::MAX_LEN as u32).map(|len| {
            let (code, _, extra_bits) = split_value(len.max(1));
            values[LENGTH + code] + extra_bits * Self::SCALE as u32
        });
        Self {
            lengths: lengths.collect(),
            values,
        }
    }

    #[inline(always)]
    pub fn literal(&self, pixel: Rgba) -> u32 {
        let [r, g, b, a] = pixel.map(usize::from);
        self.values[GREEN + g]
            + self.values[RED + r]
            + self.values[BLUE + b]
            + self.values[ALPHA + a]
    }

    #[inline(always)]
    pub fn cached(&self, index: u16) -> u32 {
        self.values[CACHE + index as usize]
    }

    #[inline(always)]
    pub fn len(&self, len: usize) -> u32 {
        self.lengths[len]
    }

    /// Returns the costs of the shortest lengths, starting from 1.
    #[inline(always)]
    pub fn short_lens(&self) -> &[u32; SHORT_LEN] {
        self.lengths[1..].first_chunk().unwrap()
    }

    #[inline(always)]
    pub fn distance(&self, distance: u32) -> u32 {
        let (code, _, extra_bits) = split_value(distance);
        self.values[DISTANCE + code] + extra_bits * Self::SCALE as u32
    }
}

/// Finds out how many bits every value needs, multiplied by [`Costs::SCALE`].
pub fn find_costs(counts: &[u32], out: &mut [u32]) {
    // Values that do not exist yet might still be used later
    let get_bits = value_bits(counts, 1, 0.4);
    for (out, &count) in out.iter_mut().zip(counts) {
        *out = (get_bits(count) * Costs::SCALE) as u32;
    }
}

/// Returns a function for how many bits are needed for a value based on how often it exists. The total is at
/// least `min_total`, and values that do not exist are treated as if they had a count of `missing`.
#[inline(always)]
pub fn value_bits(counts: &[u32], min_total: u32, missing: f32) -> impl Fn(u32) -> f32 {
    let total = counts.iter().sum::<u32>();
    let max = counts.iter().copied().max().unwrap_or(0);
    let rest = total - max;
    // A code cannot be shorter than a bit, unless there is only one
    let is_long = max > rest && rest > 0;
    let total_bits = log2(if is_long { rest } else { total }.max(min_total) as f32);
    let total_bits = total_bits + if is_long { 1.0 } else { 0.0 };
    move |count| {
        if is_long && count == max {
            return 1.0;
        }
        (total_bits - log2(if count == 0 { missing } else { count as f32 })).max(0.0)
    }
}
