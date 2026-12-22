//! Transforms blocks and decides which levels to store for them.

use super::{
    cost::{Costs, MAX_LEVEL},
    predict::STRIDE,
    tables::{AC_FACTORS, DC_FACTORS, ZIGZAG},
};
use crate::codec::simd::{nonzero_mask_16, Bytes8, Ints};

/// What a block costs, which is the error that it results in and how much space it takes up.
///
/// The error is 2^14 times the squared error of the pixels. The space is multiplied by [`Quantizers::lambda`].
pub type Score = i64;

/// Larger than any score, but adding some of these to each other still does not overflow.
const NEVER: Score = i64::MAX / 8;

/// The factors for one kind of block.
#[derive(Copy, Clone)]
pub struct Quantizer {
    /// The factors for the first and all other coefficients.
    factors: [i16; 2],
    /// These are `2^16 / factor`.
    inverse: [i16; 2],
    /// By how many bits the squared error has to be shifted.
    shift: u32,
}

impl Quantizer {
    fn new(factors: [i32; 2], shift: u32) -> Self {
        Self {
            factors: factors.map(|factor| factor as i16),
            inverse: factors.map(|factor| ((65536 + factor / 2) / factor) as i16),
            shift,
        }
    }

    /// Returns the factor of the constant component.
    pub const fn first_factor(&self) -> i16 {
        self.factors[0]
    }

    /// Returns a pair of vectors with a value for each coefficient.
    #[inline(always)]
    fn spread([first, rest]: [i16; 2]) -> [Ints; 2] {
        let rows = [first, rest, rest, rest, rest, rest, rest, rest];
        [Ints::new(&rows), Ints::splat(rest)]
    }
}

/// The factors for all kinds of blocks at a certain quality.
#[derive(Copy, Clone)]
pub struct Quantizers {
    pub luma: Quantizer,
    pub constants: Quantizer,
    pub chroma: Quantizer,
    /// How much worse a score becomes when something takes up more space.
    pub lambda: Score,
    /// The same for comparing the magnitudes of coefficients.
    pub estimate: f32,
}

impl Quantizers {
    /// Creates these from an index between 0 and 127.
    pub fn new(index: usize) -> Self {
        let (dc, ac) = (DC_FACTORS[index] as i32, AC_FACTORS[index] as i32);
        let chroma_dc = DC_FACTORS[index.min(117)] as i32;
        Self {
            luma: Quantizer::new([dc, ac], 12),
            constants: Quantizer::new([dc * 2, (ac * 155 / 100).max(8)], 10),
            chroma: Quantizer::new([chroma_dc, ac], 12),
            lambda: (1.2 * (ac * ac) as f32) as i64,
            estimate: 0.35 * ac as f32,
        }
    }
}

/// The coefficients of a block, or their levels.
pub type Block = [i16; 16];

/// Subtracts the prediction from two blocks that are next to each other, and transforms them.
#[inline(always)]
pub fn transform_pair(rows: [(Bytes8, Bytes8); 4]) -> [Ints; 4] {
    #[inline(always)]
    fn pass<const SHIFT: i32, const FIRST: i32>([a, b, c, d]: [Ints; 4]) -> [Ints; 4] {
        let (sum_0, sum_1) = (a.add(d), b.add(c));
        let (difference_0, difference_1) = (a.sub(d), b.sub(c));
        let scale = |value: Ints| {
            if FIRST == 1 {
                value.shift_left::<3>()
            } else {
                value.add(Ints::splat(7)).shift_right::<4>()
            }
        };
        [
            scale(sum_0.add(sum_1)),
            difference_1
                .combine(2217, difference_0, 5352)
                .narrow::<SHIFT>(),
            scale(sum_0.sub(sum_1)),
            difference_0
                .combine(2217, difference_1, -5352)
                .narrow::<SHIFT>(),
        ]
    }

    let rows =
        rows.map(|(source, prediction)| Ints::from_bytes(source).sub(Ints::from_bytes(prediction)));
    let columns = Ints::transpose_halves(pass::<9, 1>(rows));
    Ints::transpose_halves(pass::<16, 0>(columns))
}

/// Loads 8 pixels of 4 rows from both the image and its prediction.
#[inline(always)]
pub fn load_rows(source: &[u8], prediction: &[u8], start: usize) -> [(Bytes8, Bytes8); 4] {
    let load =
        |pixels: &[u8], y: usize| Bytes8::new(*pixels[start + y * STRIDE..].first_chunk().unwrap());
    std::array::from_fn(|y| (load(source, y), load(prediction, y)))
}

/// Splits rows of two blocks into the blocks.
#[inline(always)]
pub fn split_pair(rows: [Ints; 4]) -> [Block; 2] {
    let rows = rows.map(Ints::to_array);
    [0, 4].map(|start| std::array::from_fn(|i| rows[i / 4][start + i % 4]))
}

/// Returns the sums of the magnitudes of all coefficients in two blocks.
#[inline(always)]
pub fn sum_pair(rows: [Ints; 4]) -> [i32; 2] {
    let [a, b, c, d] = rows.map(Ints::abs);
    a.add(b).add(c.add(d)).sum_halves()
}

/// Transforms the constant components of all blocks.
pub fn transform_constants(blocks: &[Block; 16]) -> Block {
    let mut rows = [0; 16];
    for (row, blocks) in rows.chunks_exact_mut(4).zip(blocks.chunks_exact(4)) {
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| blocks[i][0] as i32);
        let (sum_0, sum_1, difference_0, difference_1) = (a + b, c + d, a - b, c - d);
        row[0] = sum_0 + sum_1;
        row[1] = sum_0 - sum_1;
        row[2] = difference_0 - difference_1;
        row[3] = difference_0 + difference_1;
    }
    let mut out = [0; 16];
    for x in 0..4 {
        let [a, b, c, d] = [0, 4, 8, 12].map(|row| rows[row + x]);
        let (sum_0, sum_1, difference_0, difference_1) = (a + b, c + d, a - b, c - d);
        out[x] = ((sum_0 + sum_1) >> 1) as i16;
        out[4 + x] = ((sum_0 - sum_1) >> 1) as i16;
        out[8 + x] = ((difference_0 - difference_1) >> 1) as i16;
        out[12 + x] = ((difference_0 + difference_1) >> 1) as i16;
    }
    out
}

/// The position after the last coefficient whose bit is set, for both halves of a mask.
static ENDS: [[u8; 256]; 2] = {
    let mut ends = [[0; 256]; 2];
    let mut position = 0;
    while position < 16 {
        let index = ZIGZAG[position] as usize;
        let mut mask = 0;
        while mask < 256 {
            if mask >> (index % 8) & 1 != 0 {
                ends[index / 8][mask] = position as u8 + 1;
            }
            mask += 1;
        }
        position += 1;
    }
    ends
};

/// Finds the levels of a block that have the best score, which is returned along with the position after the
/// last one that is not zero.
#[inline]
pub fn quantize(
    costs: &Costs,
    lambda: Score,
    quantizer: &Quantizer,
    (kind, context): (usize, usize),
    first: usize,
    coefficients: &Block,
    levels: &mut Block,
) -> (Score, usize) {
    /// Ends the block instead of adding another level.
    const END: u16 = u16::MAX;

    let mut values = *coefficients;
    if first == 1 {
        values[0] = 0;
    }
    let rows = [0, 8].map(|start| Ints::new(values[start..].first_chunk().unwrap()));
    let magnitudes = rows.map(Ints::abs);
    let error: i32 = magnitudes.iter().map(|&a| a.sum_of_products(a)).sum();
    let error = (error as Score) << quantizer.shift;
    let price = |cost: u32| cost as Score * lambda;

    // Rounding to the nearest level results in the largest one that could be useful
    let [factors, inverse] = [quantizer.factors, quantizer.inverse].map(Quantizer::spread);
    let nearest: [Ints; 2] = std::array::from_fn(|i| {
        let half = factors[i].shift_right::<1>();
        magnitudes[i].add(half).mul_high_unsigned(inverse[i])
    });
    let mask = nonzero_mask_16(nearest[0], nearest[1]);
    let end = ENDS[0][mask as usize & 255].max(ENDS[1][mask as usize >> 8]) as usize;
    let none = price(costs.has_next(kind, first, context, false));
    *levels = [0; 16];
    if end <= first {
        return (error + none, first);
    }
    let magnitudes = magnitudes.map(Ints::to_array);
    let nearest = nearest.map(Ints::to_array);

    // Go backwards, and find the best score that everything from the current position on can have for each
    // context, as this is all that depends on what comes before it
    let mut next = [0; 3];
    if end < 16 {
        next = [0, 1, 2].map(|context| price(costs.has_next(kind, end, context, false)));
        // There always has to be a level after a zero
        next[0] = NEVER;
    }
    let mut choices = [[0; 3]; 16];
    for position in (first..end).rev() {
        let index = ZIGZAG[position] as usize & 15;
        let magnitude = magnitudes[index / 8][index % 8] as i32;
        let level = (nearest[index / 8][index % 8] as usize).min(MAX_LEVEL);
        let factor = quantizer.factors[(index > 0) as usize] as i32;
        let get_score = |level: usize| {
            let value = level as i32 * factor;
            let change = value as Score * (value - 2 * magnitude) as Score;
            (change << quantizer.shift) + next[level.min(2)]
        };
        let mut current = [0; 3];
        if level == 0 {
            for (context, current) in current.iter_mut().enumerate() {
                *current = next[0] + price(costs.levels(kind, position, context)[0] as u32);
            }
        } else {
            let (upper, lower) = (get_score(level), get_score(level - 1));
            for (context, current) in current.iter_mut().enumerate() {
                let table = costs.levels(kind, position, context);
                let upper = upper + price(costs.level(table, level));
                let lower = lower + price(costs.level(table, level - 1));
                *current = upper.min(lower);
                choices[position][context] = (level - (lower < upper) as usize) as u16;
            }
        }
        for context in 1..3 {
            let score = price(costs.has_next(kind, position, context, false));
            if score < current[context] {
                current[context] = score;
                choices[position][context] = END;
            }
        }
        next = current;
    }

    let mut score = next[context];
    if context == 0 {
        score += price(costs.has_next(kind, first, 0, true));
    }
    if none <= score {
        return (error + none, first);
    }
    let mut context = context;
    let mut position = first;
    while position < end {
        let level = choices[position][context];
        if level == END {
            break;
        }
        let index = ZIGZAG[position] as usize & 15;
        let is_negative = values[index] < 0;
        levels[index] = if is_negative {
            -(level as i16)
        } else {
            level as i16
        };
        context = level.min(2) as usize;
        position += 1;
    }
    (error + score, position)
}

/// Returns the coefficients that levels result in.
#[inline(always)]
pub fn dequantize(levels: &Block, quantizer: &Quantizer) -> Block {
    let [first, rest] = Quantizer::spread(quantizer.factors);
    let (low, high) = levels.split_at(8);
    let low = Ints::new(low.try_into().unwrap()).mul(first).to_array();
    let high = Ints::new(high.try_into().unwrap()).mul(rest).to_array();
    std::array::from_fn(|i| if i < 8 { low[i] } else { high[i - 8] })
}
