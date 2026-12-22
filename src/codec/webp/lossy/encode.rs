//! Encodes lossy images.

use super::{
    arithmetic::BoolWriter,
    cost::{self, write_probabilities, Costs, Tokens, BIT},
    predict::{
        add_blocks, add_constants, find_small_predictions, inverse_constants, load_neighbors,
        predict_large, store_small, Bottom, Pixels, CHROMA, DC, DOWN_LEFT, DOWN_RIGHT, HORIZONTAL,
        HORIZONTAL_DOWN, HORIZONTAL_UP, LUMA, STRIDE, TRUE_MOTION, VERTICAL, VERTICAL_LEFT,
        VERTICAL_RIGHT,
    },
    quantize::{
        dequantize, load_rows, quantize, split_pair, sum_pair, transform_constants, transform_pair,
        Block, Quantizers, Score,
    },
    segments::{self, Segments},
    tables::{TokenProbabilities, AC_FACTORS, BLOCK_MODE_PROBABILITIES, DEFAULT_PROBABILITIES},
    yuv::{to_chroma_row, to_luma_row, ColorAverages},
};
use crate::codec::simd::{Bytes8, Ints};

/// How large the part with the modes of all macroblocks can be, in bits.
const MAX_MODE_BITS: usize = ((1 << 19) - 1) * 8;

/// How many tokens to keep in memory at most, after which the best probabilities for everything up to there are
/// used for the rest of the image as well.
const MAX_TOKENS: usize = 1 << 26;

/// How likely it is that a macroblock is not split into 4x4 blocks, and the other probabilities for modes.
const IS_LARGE: u8 = 145;

/// The bits for each mode of a macroblock, along with their probabilities.
const fn large_mode_bits(mode: u8) -> [(bool, u8); 3] {
    match mode {
        DC => [(true, IS_LARGE), (false, 156), (false, 163)],
        VERTICAL => [(true, IS_LARGE), (false, 156), (true, 163)],
        HORIZONTAL => [(true, IS_LARGE), (true, 156), (false, 128)],
        _ => [(true, IS_LARGE), (true, 156), (true, 128)],
    }
}

/// The same for the colors of a macroblock.
const fn chroma_mode_bits(mode: u8) -> &'static [(bool, u8)] {
    match mode {
        DC => &[(false, 142)],
        VERTICAL => &[(true, 142), (false, 114)],
        HORIZONTAL => &[(true, 142), (true, 114), (false, 183)],
        _ => &[(true, 142), (true, 114), (true, 183)],
    }
}

/// The same for 4x4 blocks, where the second values are the indices of probabilities.
const fn small_mode_bits(mode: u8) -> &'static [(bool, u8)] {
    match mode {
        DC => &[(false, 0)],
        TRUE_MOTION => &[(true, 0), (false, 1)],
        VERTICAL => &[(true, 0), (true, 1), (false, 2)],
        HORIZONTAL => &[(true, 0), (true, 1), (true, 2), (false, 3), (false, 4)],
        DOWN_RIGHT => &[
            (true, 0),
            (true, 1),
            (true, 2),
            (false, 3),
            (true, 4),
            (false, 5),
        ],
        VERTICAL_RIGHT => &[
            (true, 0),
            (true, 1),
            (true, 2),
            (false, 3),
            (true, 4),
            (true, 5),
        ],
        DOWN_LEFT => &[(true, 0), (true, 1), (true, 2), (true, 3), (false, 6)],
        VERTICAL_LEFT => &[
            (true, 0),
            (true, 1),
            (true, 2),
            (true, 3),
            (true, 6),
            (false, 7),
        ],
        HORIZONTAL_DOWN => &[
            (true, 0),
            (true, 1),
            (true, 2),
            (true, 3),
            (true, 6),
            (true, 7),
            (false, 8),
        ],
        HORIZONTAL_UP => &[
            (true, 0),
            (true, 1),
            (true, 2),
            (true, 3),
            (true, 6),
            (true, 7),
            (true, 8),
        ],
        _ => &[],
    }
}

/// How much it costs to store each mode.
struct ModeCosts {
    large: [u32; 4],
    chroma: [u32; 4],
    /// For the modes of the blocks above and to the left.
    small: Box<[[[u16; 10]; 10]; 10]>,
    /// For using 4x4 blocks at all.
    is_small: u32,
}

impl ModeCosts {
    fn new(costs: &Costs) -> Self {
        let sum = |bits: &[(bool, u8)]| bits.iter().map(|&(bit, p)| costs.bit(bit, p)).sum::<u32>();
        let mut small = Box::new([[[0; 10]; 10]; 10]);
        for (small, probabilities) in small.iter_mut().zip(&BLOCK_MODE_PROBABILITIES) {
            for (small, probabilities) in small.iter_mut().zip(probabilities) {
                for (mode, out) in (0..).zip(small) {
                    let bits = small_mode_bits(mode).iter();
                    let bits = bits.map(|&(bit, i)| costs.bit(bit, probabilities[i as usize]));
                    *out = bits.sum::<u32>() as u16;
                }
            }
        }
        Self {
            large: [0, 1, 2, 3].map(|mode| sum(&large_mode_bits(mode))),
            chroma: [0, 1, 2, 3].map(|mode| sum(chroma_mode_bits(mode))),
            small,
            is_small: costs.bit(false, IS_LARGE),
        }
    }

    /// The cost of a macroblock with nothing but the cheapest modes.
    const fn cheapest(&self) -> usize {
        (self.large[DC as usize] + self.chroma[DC as usize]) as usize
    }
}

/// Which modes a macroblock uses.
#[derive(Copy, Clone)]
struct Macroblock {
    segment: u8,
    /// The mode of the entire macroblock, or `None` if every 4x4 block has a different one.
    mode: Option<u8>,
    modes: [u8; 16],
    chroma_mode: u8,
    is_skipped: bool,
}

/// Whether blocks that are next to the current one have any coefficients, and which modes they use.
#[derive(Copy, Clone, Default)]
struct Neighbor {
    luma: [bool; 4],
    chroma: [[bool; 2]; 2],
    constants: bool,
    modes: [u8; 4],
    /// By how much the constant components of the colors are off.
    errors: [[i16; 2]; 2],
}

/// The levels of some blocks, along with the position after the last one of each.
#[derive(Clone)]
struct Levels<const COUNT: usize> {
    blocks: [Block; COUNT],
    ends: [usize; COUNT],
}

impl<const COUNT: usize> Levels<COUNT> {
    const fn new() -> Self {
        Self {
            blocks: [[0; 16]; COUNT],
            ends: [0; COUNT],
        }
    }
}

/// The best way that was found to encode the luminance of a macroblock.
struct Luma {
    score: Score,
    /// How many bits the modes take up, in units of [`BIT`].
    mode_bits: usize,
    mode: Option<u8>,
    modes: [u8; 16],
    levels: Levels<16>,
    constants: Block,
    constants_end: usize,
}

/// Returns the location of a 4x4 block.
const fn block_start(index: usize) -> usize {
    LUMA + index / 4 * 4 * STRIDE + index % 4 * 4
}

/// 16 rows of the image, which are split into a luminance and two colors.
struct Rows {
    luma: Vec<u8>,
    chroma: [Vec<u8>; 2],
    /// The width of the luminance, which is a multiple of 16.
    stride: usize,
    /// The channels of all pixels, including transparency.
    channels: [Vec<u8>; 4],
    averages: ColorAverages,
}

impl Rows {
    fn new(columns: usize) -> Self {
        let stride = columns * 16;
        Self {
            luma: vec![0; stride * 16],
            chroma: [(); 2].map(|()| vec![0; stride / 2 * 8]),
            stride,
            channels: [(); 4].map(|()| vec![0; stride * 16]),
            averages: ColorAverages::new(),
        }
    }

    /// Reads up to 16 rows, and repeats the last pixels until everything is filled.
    fn load(&mut self, data: &[u8], channels: usize, width: usize) {
        let stride = self.stride;
        let rows = data.len() / (width * channels);
        for y in 0..rows {
            let row = &data[y * width * channels..][..width * channels];
            let mut out = self
                .channels
                .each_mut()
                .map(|channel| &mut channel[y * stride..][..stride]);
            if channels == 3 {
                split_row::<3>(row, &mut out);
            } else {
                split_row::<4>(row, &mut out);
            }
            for channel in out.into_iter().take(channels) {
                let last = channel[width - 1];
                channel[width..].fill(last);
            }
        }
        for channel in self.channels.iter_mut().take(channels) {
            for y in rows..16 {
                channel.copy_within((rows - 1) * stride..rows * stride, y * stride);
            }
        }
        if channels == 4 && self.channels[3].contains(&0) {
            self.hide_transparent();
        }

        for (y, out) in self.luma.chunks_exact_mut(stride).enumerate() {
            let [r, g, b, _] = &self.channels;
            to_luma_row([r, g, b].map(|c| &c[y * stride..][..stride]), out);
        }
        if channels == 4 && self.channels[3].iter().any(|&alpha| alpha < 255) {
            self.weigh_colors();
        }
        let [r, g, b, _] = &self.channels;
        let [u, v] = &mut self.chroma;
        let out = u
            .chunks_exact_mut(stride / 2)
            .zip(v.chunks_exact_mut(stride / 2));
        for (y, (u, v)) in out.enumerate() {
            let rows = [r, g, b]
                .map(|channel| [y * 2, y * 2 + 1].map(|row| &channel[row * stride..][..stride]));
            to_chroma_row(&self.averages, rows, u, v);
        }
    }

    /// Replaces the colors of transparent pixels with ones that are similar to what is next to them.
    fn hide_transparent(&mut self) {
        const SIZE: usize = 8;

        let [colors @ .., alpha] = &mut self.channels;
        // Something without any visible pixels continues with the previous color
        let mut average = [0; 3];
        for y in (0..16).step_by(SIZE) {
            for x in (0..self.stride).step_by(SIZE) {
                let start = y * self.stride + x;
                let rows = (0..SIZE).map(|row| start + row * self.stride);
                let mut visible = 0;
                for start in rows.clone() {
                    let alpha = &alpha[start..start + SIZE];
                    visible += alpha.iter().filter(|&&alpha| alpha > 0).count();
                }
                if visible == SIZE * SIZE {
                    continue;
                }
                for (color, average) in colors.iter_mut().zip(&mut average) {
                    let mut sum = 0;
                    for start in rows.clone() {
                        let pixels = color[start..start + SIZE].iter();
                        let pixels = pixels.zip(&alpha[start..start + SIZE]);
                        sum += pixels
                            .map(|(&color, &alpha)| if alpha > 0 { color as usize } else { 0 })
                            .sum::<usize>();
                    }
                    if let Some(value) = sum.checked_div(visible) {
                        *average = value as u8;
                    }
                    for start in rows.clone() {
                        let pixels = color[start..start + SIZE].iter_mut();
                        for (color, &alpha) in pixels.zip(&alpha[start..start + SIZE]) {
                            if alpha == 0 {
                                *color = *average;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Makes pixels that share a color use the average of them, where ones that can barely be seen matter less.
    fn weigh_colors(&mut self) {
        let [colors @ .., alpha] = &mut self.channels;
        for y in (0..16).step_by(2) {
            for x in (0..self.stride).step_by(2) {
                let start = y * self.stride + x;
                let pixels = [
                    start,
                    start + 1,
                    start + self.stride,
                    start + self.stride + 1,
                ];
                let weights = pixels.map(|i| alpha[i] as u32);
                let total = weights.iter().sum::<u32>();
                if total == 0 || weights == [weights[0]; 4] {
                    continue;
                }
                for color in &mut *colors {
                    let values = pixels.iter().zip(weights);
                    let sum = values
                        .map(|(&i, weight)| color[i] as u32 * weight)
                        .sum::<u32>();
                    let average = ((sum + total / 2) / total) as u8;
                    for i in pixels {
                        color[i] = average;
                    }
                }
            }
        }
    }

    /// Copies a macroblock to where it is expected to be.
    fn get(&self, x: usize, out: &mut Pixels) {
        for y in 0..16 {
            let row = &self.luma[y * self.stride + x * 16..][..16];
            out[LUMA + y * STRIDE..][..16].copy_from_slice(row);
        }
        for (plane, start) in self.chroma.iter().zip(CHROMA) {
            for y in 0..8 {
                let row = &plane[y * self.stride / 2 + x * 8..][..8];
                out[start + y * STRIDE..][..8].copy_from_slice(row);
            }
        }
    }

    /// Whether nothing of a macroblock can be seen.
    fn is_invisible(&self, x: usize) -> bool {
        (0..16).all(|y| {
            let row = &self.channels[3][y * self.stride + x * 16..][..16];
            row.iter().all(|&alpha| alpha == 0)
        })
    }
}

fn split_row<const CHANNELS: usize>(row: &[u8], out: &mut [&mut [u8]; 4]) {
    for (channel, out) in out.iter_mut().enumerate().take(CHANNELS) {
        for (out, pixel) in out.iter_mut().zip(row.chunks_exact(CHANNELS)) {
            *out = pixel[channel];
        }
    }
}

struct Encoder {
    costs: Costs,
    mode_costs: ModeCosts,
    /// The factors for the segment of the current macroblock.
    quantizers: Quantizers,
    /// The macroblock that is being encoded.
    source: Pixels,
    /// What decoders will have in its place.
    pixels: Pixels,
    bottoms: Vec<Bottom>,
    tokens: Tokens,
    /// Whether macroblocks without any coefficients can be marked as such.
    can_skip: bool,
}

impl Encoder {
    const fn price(&self, cost: u32) -> Score {
        cost as Score * self.quantizers.lambda
    }

    /// Estimates how good predictions are based on the magnitude of what is left.
    fn estimate(&self, sum: i32, cost: u32) -> i32 {
        // What costs the same as the smallest level is about as bad as an error with the size of a factor
        sum * 256 + (cost as f32 * self.quantizers.estimate) as i32
    }

    /// Finds the best mode that applies to the entire macroblock.
    fn encode_large(
        &mut self,
        neighbors: (bool, bool),
        above: &Neighbor,
        left: &Neighbor,
        is_restricted: bool,
    ) -> Luma {
        // Compare the predictions first, as only the ones that seem to be good are worth trying out
        let mut all_blocks = [[[0; 16]; 16]; 4];
        let mut all_constants = [[0; 16]; 4];
        let mut estimates = [0; 4];
        for mode in 0..4 {
            predict_large::<16>(&mut self.pixels, LUMA, mode as u8, neighbors);
            let blocks = &mut all_blocks[mode];
            let mut sum = 0;
            for i in (0..16).step_by(2) {
                let rows = transform_pair(load_rows(&self.source, &self.pixels, block_start(i)));
                let [a, b] = sum_pair(rows);
                sum += a + b;
                [blocks[i], blocks[i + 1]] = split_pair(rows);
            }
            let first = blocks.iter().map(|block| block[0].abs() as i32);
            sum -= first.sum::<i32>();
            let constants = transform_constants(blocks);
            // These have twice the size as they would in a normal block
            let sizes = constants.iter().map(|&value| value.unsigned_abs() as i32);
            sum += sizes.sum::<i32>() / 2;
            all_constants[mode] = constants;
            estimates[mode] = self.estimate(sum, self.mode_costs.large[mode]);
        }
        if is_restricted {
            estimates = [0, i32::MAX, i32::MAX, i32::MAX];
        }

        let mut best: Option<Luma> = None;
        let mut limit = i32::MAX - 1;
        for _ in 0..2 {
            let (mode, estimate) = find_smallest(&estimates);
            if estimate > limit {
                break;
            }
            limit = limit.min(find_limit(estimate));
            estimates[mode] = i32::MAX;
            let (blocks, constants) = (&all_blocks[mode], &all_constants[mode]);
            let bits = self.mode_costs.large[mode];
            let mut luma = Luma {
                score: self.price(bits),
                mode_bits: bits as usize,
                mode: Some(mode as u8),
                modes: [mode as u8; 16],
                levels: Levels::new(),
                constants: [0; 16],
                constants_end: 0,
            };
            let context = above.constants as usize + left.constants as usize;
            let lambda = self.quantizers.lambda;
            let (score, end) = quantize(
                &self.costs,
                lambda,
                &self.quantizers.constants,
                (cost::CONSTANTS, context),
                0,
                constants,
                &mut luma.constants,
            );
            luma.score += score;
            luma.constants_end = end;
            let (mut above, mut left) = (above.luma, left.luma);
            for (i, block) in blocks.iter().enumerate() {
                let context = above[i % 4] as usize + left[i / 4] as usize;
                let (score, end) = quantize(
                    &self.costs,
                    lambda,
                    &self.quantizers.luma,
                    (cost::LUMA_WITHOUT_CONSTANT, context),
                    1,
                    block,
                    &mut luma.levels.blocks[i],
                );
                luma.score += score;
                luma.levels.ends[i] = end;
                above[i % 4] = end > 1;
                left[i / 4] = end > 1;
            }
            if best.as_ref().is_none_or(|best| luma.score < best.score) {
                best = Some(luma);
            }
        }
        best.unwrap()
    }

    /// Finds the best mode for every 4x4 block, unless that is worse than the given score. The pixels are
    /// already changed by this.
    fn encode_small(
        &mut self,
        max_score: Score,
        above: &Neighbor,
        left: &Neighbor,
        allowed: usize,
    ) -> Option<Luma> {
        let mut bits = self.mode_costs.is_small;
        let mut luma = Luma {
            score: self.price(bits),
            mode_bits: 0,
            mode: None,
            modes: [0; 16],
            levels: Levels::new(),
            constants: [0; 16],
            constants_end: 0,
        };
        let (mut above, mut left) = (*above, *left);
        for i in 0..16 {
            let start = block_start(i);
            let (x, y) = (i % 4, i / 4);
            let costs = &self.mode_costs.small[above.modes[x] as usize][left.modes[y] as usize];
            let source: [Bytes8; 4] = std::array::from_fn(|row| {
                let row: [u8; 4] = *self.source[start + row * STRIDE..].first_chunk().unwrap();
                Bytes8::new(join(row, row))
            });
            let predictions = find_small_predictions(&self.pixels, start);
            let mut estimates = [0; 10];
            let mut coefficients = [[Ints::splat(0); 4]; 5];
            for (i, rows) in coefficients.iter_mut().enumerate() {
                let (a, b) = (&predictions[i * 2], &predictions[i * 2 + 1]);
                *rows = transform_pair(
                    [0, 1, 2, 3].map(|row| (source[row], Bytes8::new(join(a[row], b[row])))),
                );
                let [a, b] = sum_pair(*rows);
                estimates[i * 2] = self.estimate(a, costs[i * 2] as u32);
                estimates[i * 2 + 1] = self.estimate(b, costs[i * 2 + 1] as u32);
            }

            let context = above.luma[x] as usize + left.luma[y] as usize;
            let mut best = (Score::MAX, 0, 0);
            let mut limit = i32::MAX;
            for _ in 0..3 {
                let (mode, estimate) = find_smallest(&estimates);
                if estimate > limit {
                    break;
                }
                limit = limit.min(find_limit(estimate));
                estimates[mode] = i32::MAX;
                let mut levels = [0; 16];
                let (score, end) = quantize(
                    &self.costs,
                    self.quantizers.lambda,
                    &self.quantizers.luma,
                    (cost::LUMA, context),
                    0,
                    &split_pair(coefficients[mode / 2])[mode % 2],
                    &mut levels,
                );
                let score = score + self.price(costs[mode] as u32);
                if score < best.0 {
                    best = (score, mode, end);
                    luma.levels.blocks[i] = levels;
                }
            }
            let (score, mode, end) = best;
            luma.score += score;
            bits += costs[mode] as u32;
            if luma.score >= max_score || bits as usize > allowed {
                return None;
            }
            luma.levels.ends[i] = end;
            luma.modes[i] = mode as u8;
            above.modes[x] = mode as u8;
            left.modes[y] = mode as u8;
            above.luma[x] = end > 0;
            left.luma[y] = end > 0;

            store_small(&mut self.pixels, start, &predictions[mode]);
            if end > 0 {
                let block = dequantize(&luma.levels.blocks[i], &self.quantizers.luma);
                let mut both = [0; 32];
                both[..16].copy_from_slice(&block);
                add_blocks(&mut self.pixels, start, &both);
            }
        }
        luma.mode_bits = bits as usize;
        Some(luma)
    }

    /// Replaces the pixels with what a mode for the entire macroblock results in.
    fn reconstruct_large(&mut self, luma: &Luma, mode: u8, neighbors: (bool, bool)) {
        predict_large::<16>(&mut self.pixels, LUMA, mode, neighbors);
        let mut blocks = [[0; 16]; 24];
        for (out, levels) in blocks.iter_mut().zip(&luma.levels.blocks) {
            *out = dequantize(levels, &self.quantizers.luma);
        }
        let constants = dequantize(&luma.constants, &self.quantizers.constants);
        inverse_constants(&constants, &mut blocks);
        for i in (0..16).step_by(2) {
            let ends = &luma.levels.ends[i..i + 2];
            self.add_pair(block_start(i), &blocks[i..i + 2], ends);
        }
    }

    fn add_pair(&mut self, start: usize, blocks: &[Block], ends: &[usize]) {
        if ends[0].max(ends[1]) > 1 {
            let both = blocks.as_flattened().first_chunk().unwrap();
            add_blocks(&mut self.pixels, start, both);
        } else {
            add_constants(&mut self.pixels, start, blocks[0][0], blocks[1][0]);
        }
    }

    /// Finds the best mode for the colors.
    fn encode_chroma(
        &mut self,
        neighbors: (bool, bool),
        above: &mut Neighbor,
        left: &mut Neighbor,
        is_restricted: bool,
    ) -> (u8, Levels<8>) {
        let mut all_blocks = [[[0; 16]; 8]; 4];
        let mut estimates = [0; 4];
        for mode in 0..4 {
            let blocks = &mut all_blocks[mode];
            let mut sum = 0;
            for (plane, start) in CHROMA.into_iter().enumerate() {
                predict_large::<8>(&mut self.pixels, start, mode as u8, neighbors);
                for y in 0..2 {
                    let start = start + y * 4 * STRIDE;
                    let rows = transform_pair(load_rows(&self.source, &self.pixels, start));
                    let [a, b] = sum_pair(rows);
                    sum += a + b;
                    let i = plane * 4 + y * 2;
                    [blocks[i], blocks[i + 1]] = split_pair(rows);
                }
            }
            estimates[mode] = self.estimate(sum, self.mode_costs.chroma[mode]);
        }
        if is_restricted {
            estimates = [0, i32::MAX, i32::MAX, i32::MAX];
        }

        let mut best = (Score::MAX, DC, Levels::new());
        let mut best_errors = [[[0; 2]; 2]; 2];
        let mut limit = i32::MAX - 1;
        for _ in 0..2 {
            let (mode, estimate) = find_smallest(&estimates);
            if estimate > limit {
                break;
            }
            limit = limit.min(find_limit(estimate));
            estimates[mode] = i32::MAX;
            let blocks = &all_blocks[mode];
            let mut score = self.price(self.mode_costs.chroma[mode]);
            let mut levels = Levels::new();
            let mut errors = [above.errors, left.errors];
            let (mut above, mut left) = (above.chroma, left.chroma);
            for (i, block) in blocks.iter().enumerate() {
                // Errors that are too small to be worth fixing would otherwise add up to large areas that have a
                // slightly different color, so make the next blocks compensate for them
                let mut block = *block;
                let [above_error, left_error] =
                    [errors[0][i / 4][i % 2], errors[1][i / 4][i / 2 % 2]];
                block[0] += (7 * above_error + 8 * left_error) >> 4;
                let (above, left) = (&mut above[i / 4][i % 2], &mut left[i / 4][i / 2 % 2]);
                let context = *above as usize + *left as usize;
                let (block_score, end) = quantize(
                    &self.costs,
                    self.quantizers.lambda,
                    &self.quantizers.chroma,
                    (cost::CHROMA, context),
                    0,
                    &block,
                    &mut levels.blocks[i],
                );
                let error = block[0] - levels.blocks[i][0] * self.quantizers.chroma.first_factor();
                errors[0][i / 4][i % 2] = error;
                errors[1][i / 4][i / 2 % 2] = error;
                score += block_score;
                levels.ends[i] = end;
                *above = end > 0;
                *left = end > 0;
            }
            if score < best.0 {
                best = (score, mode as u8, levels);
                best_errors = errors;
            }
        }

        let (_, mode, levels) = best;
        [above.errors, left.errors] = best_errors;
        for (plane, start) in CHROMA.into_iter().enumerate() {
            predict_large::<8>(&mut self.pixels, start, mode, neighbors);
            for y in 0..2 {
                let i = plane * 4 + y * 2;
                let blocks =
                    [i, i + 1].map(|i| dequantize(&levels.blocks[i], &self.quantizers.chroma));
                self.add_pair(start + y * 4 * STRIDE, &blocks, &levels.ends[i..i + 2]);
            }
        }
        (mode, levels)
    }

    /// Encodes the macroblock that is in [`Self::source`]. At most as many bits as given can be used for its
    /// modes, which are in units of [`BIT`].
    fn encode(
        &mut self,
        (x, y): (usize, usize),
        above: &mut Neighbor,
        left: &mut Neighbor,
        allowed: usize,
        is_invisible: bool,
    ) -> (Macroblock, usize) {
        load_neighbors(&mut self.pixels, &self.bottoms, x, y);
        let neighbors = (x > 0, y > 0);
        if is_invisible {
            predict_large::<16>(&mut self.pixels, LUMA, DC, neighbors);
            for start in CHROMA {
                predict_large::<8>(&mut self.pixels, start, DC, neighbors);
            }
            self.bottoms[x] = Bottom::new(&self.pixels);
            *above = Neighbor::default();
            *left = Neighbor::default();
            if !self.can_skip {
                self.store(
                    true,
                    (&Levels::new(), &[0; 16], 0),
                    &Levels::new(),
                    above,
                    left,
                );
            }
            let macroblock = Macroblock {
                segment: 0,
                mode: Some(DC),
                modes: [DC; 16],
                chroma_mode: DC,
                is_skipped: true,
            };
            return (macroblock, self.mode_costs.cheapest());
        }

        // Only the cheapest modes are guaranteed to fit if there is less than the others could need
        let [large_max, chroma_max] = [&self.mode_costs.large, &self.mode_costs.chroma]
            .map(|costs| costs.iter().copied().max().unwrap_or(0) as usize);
        let is_restricted = allowed < large_max + chroma_max;
        let mut luma = self.encode_large(neighbors, above, left, is_restricted);
        let allowed = allowed.saturating_sub(chroma_max);
        if let Some(small) = self.encode_small(luma.score, above, left, allowed) {
            luma = small;
        } else if let Some(mode) = luma.mode {
            self.reconstruct_large(&luma, mode, neighbors);
        }
        let (chroma_mode, chroma) = self.encode_chroma(neighbors, above, left, is_restricted);
        self.bottoms[x] = Bottom::new(&self.pixels);

        for (i, &mode) in luma.modes.iter().enumerate() {
            above.modes[i % 4] = mode;
            left.modes[i / 4] = mode;
        }
        let first = luma.mode.is_some() as usize;
        let is_skipped = self.can_skip
            && luma.constants_end == 0
            && luma.levels.ends.iter().all(|&end| end <= first)
            && chroma.ends.iter().all(|&end| end == 0);
        if is_skipped {
            for neighbor in [above, left] {
                neighbor.luma = [false; 4];
                neighbor.chroma = [[false; 2]; 2];
                neighbor.constants &= first == 0;
            }
        } else {
            let constants = (&luma.levels, &luma.constants, luma.constants_end);
            self.store(luma.mode.is_some(), constants, &chroma, above, left);
        }
        let macroblock = Macroblock {
            segment: 0,
            mode: luma.mode,
            modes: luma.modes,
            chroma_mode,
            is_skipped,
        };
        let chroma_bits = self.mode_costs.chroma[chroma_mode as usize] as usize;
        (macroblock, luma.mode_bits + chroma_bits)
    }

    /// Adds all levels of a macroblock to the output.
    fn store(
        &mut self,
        has_constants: bool,
        (luma, constants, constants_end): (&Levels<16>, &Block, usize),
        chroma: &Levels<8>,
        above: &mut Neighbor,
        left: &mut Neighbor,
    ) {
        let tokens = &mut self.tokens;
        let (mut kind, mut first) = (cost::LUMA, 0);
        if has_constants {
            let context = above.constants as usize + left.constants as usize;
            tokens.add_block(cost::CONSTANTS, context, constants, 0, constants_end);
            above.constants = constants_end > 0;
            left.constants = constants_end > 0;
            (kind, first) = (cost::LUMA_WITHOUT_CONSTANT, 1);
        }
        for (i, (levels, &end)) in luma.blocks.iter().zip(&luma.ends).enumerate() {
            let (above, left) = (&mut above.luma[i % 4], &mut left.luma[i / 4]);
            tokens.add_block(kind, *above as usize + *left as usize, levels, first, end);
            *above = end > first;
            *left = end > first;
        }
        for (i, (levels, &end)) in chroma.blocks.iter().zip(&chroma.ends).enumerate() {
            let above = &mut above.chroma[i / 4][i % 2];
            let left = &mut left.chroma[i / 4][i / 2 % 2];
            let context = *above as usize + *left as usize;
            tokens.add_block(cost::CHROMA, context, levels, 0, end);
            *above = end > 0;
            *left = end > 0;
        }
    }
}

/// Returns the smallest value along with its index.
#[inline(always)]
fn find_smallest<const COUNT: usize>(values: &[i32; COUNT]) -> (usize, i32) {
    let mut smallest = (0, values[0]);
    for (i, &value) in values.iter().enumerate().skip(1) {
        if value < smallest.1 {
            smallest = (i, value);
        }
    }
    smallest
}

/// Returns how large another estimate can be for it to still be worth trying out.
#[inline(always)]
const fn find_limit(estimate: i32) -> i32 {
    estimate.saturating_add(estimate / 2)
}

#[inline(always)]
fn join(first: [u8; 4], second: [u8; 4]) -> [u8; 8] {
    let [first, second] = [first, second].map(|half| u32::from_le_bytes(half) as u64);
    (first | second << 32).to_le_bytes()
}

/// Returns which factors to use for a quality between 0 and 100.
fn find_quality_index(quality: f32) -> usize {
    let quality = quality / 100.0;
    // This results in the same quality as other encoders do, for which the commonly used ones around 75 are in
    // the middle. The size is about proportional to the inverse of the third power of the factors.
    let size = if quality < 0.75 {
        quality * (2.0 / 3.0)
    } else {
        2.0 * quality - 1.0
    };
    // Others then use a lower index for most macroblocks, which this makes up for
    (127.0 * (1.0 - size.cbrt()) * 0.83).clamp(0.0, 127.0) as usize
}

/// Writes everything that applies to the entire image, and the modes of all macroblocks.
fn write_header(
    segments: &Segments,
    probabilities: &TokenProbabilities,
    macroblocks: &[Macroblock],
    columns: usize,
    can_skip: bool,
) -> Vec<u8> {
    let mut writer = BoolWriter::new();
    // The color space, and that pixels have to be limited
    writer.write_int(0, 2);

    // How often each side of a decision that depends on the segment is used
    let mut segment_counts = [0; segments::COUNT];
    for macroblock in macroblocks {
        segment_counts[macroblock.segment as usize] += 1;
    }
    let [a, b, c, d] = segment_counts;
    let segment_probabilities =
        [(a + b, c + d), (a, b), (c, d)].map(|(zeros, ones): (usize, usize)| {
            (zeros * 256 / (zeros + ones).max(1)).clamp(1, 255) as u8
        });
    let has_segments = !segments.map.is_empty();
    let filter_levels = segments
        .quality_indices
        .map(|index| (AC_FACTORS[index] as f32 * 0.3) as u32)
        // Weaker ones only make images worse
        .map(|level| if level < 3 { 0 } else { level.min(63) });
    writer.write_flag(has_segments);
    if has_segments {
        // Both the map and the qualities are stored, where the latter are not relative to another one
        writer.write_int(0b111, 3);
        for index in segments.quality_indices {
            writer.write_flag(true);
            writer.write_int((index as u32) << 1, 7 + 1);
        }
        for level in filter_levels {
            writer.write_flag(true);
            writer.write_int(level << 1, 6 + 1);
        }
        for probability in segment_probabilities {
            writer.write_flag(true);
            writer.write_int(probability as u32, 8);
        }
    }

    writer.write_flag(false);
    writer.write_int(filter_levels.into_iter().max().unwrap_or(0), 6);
    // No sharpness, the same filters for all modes, and only one part with coefficients
    writer.write_int(0, 3 + 1 + 2);
    writer.write_int(segments.quality_indices[0] as u32, 7);
    // None of the factors differ from the usual ones, and there is no next image
    writer.write_int(0, 5 + 1);
    write_probabilities(&mut writer, probabilities, &DEFAULT_PROBABILITIES);

    let skipped = macroblocks
        .iter()
        .filter(|macroblock| macroblock.is_skipped);
    let not_skipped = macroblocks.len() - skipped.count();
    let skip_probability = (not_skipped * 256 / macroblocks.len()).clamp(1, 255) as u8;
    writer.write_flag(can_skip);
    if can_skip {
        writer.write_int(skip_probability as u32, 8);
    }

    let mut above = vec![[DC; 4]; columns];
    for row in macroblocks.chunks(columns) {
        let mut left = [DC; 4];
        for (macroblock, above) in row.iter().zip(&mut above) {
            if has_segments {
                let segment = macroblock.segment;
                let [first, rest @ ..] = segment_probabilities;
                writer.write(segment >= 2, first);
                writer.write(segment % 2 > 0, rest[segment as usize / 2]);
            }
            if can_skip {
                writer.write(macroblock.is_skipped, skip_probability);
            }
            if let Some(mode) = macroblock.mode {
                for (bit, probability) in large_mode_bits(mode) {
                    writer.write(bit, probability);
                }
                *above = [mode; 4];
                left = [mode; 4];
            } else {
                writer.write(false, IS_LARGE);
                for (i, &mode) in macroblock.modes.iter().enumerate() {
                    let (above, left) = (&mut above[i % 4], &mut left[i / 4]);
                    let probabilities = &BLOCK_MODE_PROBABILITIES[*above as usize][*left as usize];
                    for &(bit, index) in small_mode_bits(mode) {
                        writer.write(bit, probabilities[index as usize]);
                    }
                    *above = mode;
                    *left = mode;
                }
            }
            for &(bit, probability) in chroma_mode_bits(macroblock.chroma_mode) {
                writer.write(bit, probability);
            }
        }
    }
    writer.finish()
}

/// Encodes an image with 3 or 4 channels, where the last one is ignored except for that the colors of
/// transparent pixels do not matter. The quality is between 0 and 100.
pub fn encode(data: &[u8], channels: usize, width: usize, height: usize, quality: f32) -> Vec<u8> {
    let quality_index = find_quality_index(quality);
    let (columns, row_count) = (width.div_ceil(16), height.div_ceil(16));
    let count = columns * row_count;

    let costs = Costs::new(&DEFAULT_PROBABILITIES);
    let mode_costs = ModeCosts::new(&costs);
    // The cheapest modes always have to fit, so everything beyond that is what can be chosen freely. For most
    // images, this is a lot more than they could ever use.
    let cheapest = mode_costs.cheapest();
    let max_bits = (MAX_MODE_BITS - 16384) * BIT as usize;
    // Storing which macroblocks are empty needs up to one bit for each of them
    let can_skip = count * (cheapest + BIT as usize) <= max_bits;
    let mut reserved = cheapest + if can_skip { BIT as usize } else { 0 };
    let mut segments = Segments::new(quality_index);
    if count >= 16 && count * (reserved + 2 * BIT as usize) <= max_bits {
        segments = Segments::find(data, channels, width, height, quality_index);
        reserved += 2 * BIT as usize;
    }
    let quantizers = segments.quality_indices.map(Quantizers::new);

    let mut encoder = Encoder {
        costs,
        mode_costs,
        quantizers: quantizers[0],
        source: [0; STRIDE * 26],
        pixels: [0; STRIDE * 26],
        bottoms: vec![Bottom::default(); columns],
        tokens: Tokens::new(),
        can_skip,
    };
    let mut rows = Rows::new(columns);
    let mut above = vec![Neighbor::default(); columns];
    let mut macroblocks = Vec::with_capacity(count);
    let mut remaining = max_bits - count * reserved;
    let mut next_update = 64;
    let mut fixed_probabilities = None;
    for (y, data) in data.chunks(width * channels * 16).enumerate() {
        rows.load(data, channels, width);
        let mut left = Neighbor::default();
        for (x, above) in above.iter_mut().enumerate() {
            rows.get(x, &mut encoder.source);
            // What is left is shared equally, but not using all of it leaves more for others
            let allowed = remaining / (count - macroblocks.len()).div_ceil(16);
            let is_invisible = channels == 4 && rows.is_invisible(x);
            let allowed = allowed.min(remaining) + cheapest;
            let segment = segments.map.get(macroblocks.len()).copied().unwrap_or(0);
            encoder.quantizers = quantizers[segment as usize];
            let (mut macroblock, bits) =
                encoder.encode((x, y), above, &mut left, allowed, is_invisible);
            #[cfg(test)]
            super::tests::record(&encoder.pixels);
            remaining -= bits - cheapest;
            macroblock.segment = segment;
            macroblocks.push(macroblock);
        }
        if let Some(probabilities) = &fixed_probabilities {
            encoder.tokens.flush(probabilities);
        } else if macroblocks.len() >= next_update || encoder.tokens.len() > MAX_TOKENS {
            // Make sure that the costs are not too different from what they end up being
            let tokens = &encoder.tokens;
            let probabilities = tokens.find_probabilities(&encoder.costs, &DEFAULT_PROBABILITIES);
            encoder.costs.update(&probabilities);
            if tokens.len() > MAX_TOKENS {
                fixed_probabilities = Some(probabilities);
            }
            next_update = macroblocks.len() + (macroblocks.len() / 2).min(count / 8).max(64);
        }
    }

    let Encoder {
        costs, mut tokens, ..
    } = encoder;
    let probabilities = fixed_probabilities
        .unwrap_or_else(|| tokens.find_probabilities(&costs, &DEFAULT_PROBABILITIES));
    let modes = write_header(&segments, &probabilities, &macroblocks, columns, can_skip);
    tokens.flush(&probabilities);
    let coefficients = tokens.finish();

    let mut out = Vec::with_capacity(10 + modes.len() + coefficients.len());
    // This is an image that does not depend on others, and which is shown
    let tag = 1 << 4 | (modes.len() as u32) << 5;
    out.extend_from_slice(&tag.to_le_bytes()[..3]);
    out.extend_from_slice(&[0x9D, 0x01, 0x2A]);
    out.extend_from_slice(&(width as u16).to_le_bytes());
    out.extend_from_slice(&(height as u16).to_le_bytes());
    out.extend_from_slice(&modes);
    out.extend_from_slice(&coefficients);
    out
}
