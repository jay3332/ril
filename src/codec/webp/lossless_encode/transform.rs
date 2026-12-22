//! Applies transforms that make images easier to compress.

use super::{
    histogram::{find_costs, Costs},
    subtract, Rgba,
};
use crate::codec::simd::{Bytes16, Sum};

pub const BLACK: Rgba = [0, 0, 0, 255];
/// Modes that work well for most images, for when there is no time to try all of them.
const FAST_MODES: [u8; 4] = [1, 2, 7, 12];
/// The other ones are almost never the best.
const GOOD_MODES: [u8; 9] = [11, 12, 13, 7, 5, 10, 1, 2, 3];

multiversion! {
/// Writes the differences of pixels to what a mode predicts. There have to be pixels to the left and above.
pub fn subtract_prediction(
    mode: u8,
    pixels: &[Rgba],
    start: usize,
    width: usize,
    out: &mut [Rgba],
) {
    #[inline(always)]
    fn subtract_each(
        out: &mut [Rgba],
        [current, a, b, c]: [&[Rgba]; 4],
        predict: impl Fn(u8, u8, u8) -> u8,
    ) {
        // Every channel is on its own, so there is no need to know which bytes belong to the same pixel
        let out = out.as_flattened_mut();
        let len = out.len();
        let [current, a, b, c] = [current, a, b, c].map(|pixels| &pixels.as_flattened()[..len]);
        for i in 0..len {
            out[i] = current[i].wrapping_sub(predict(a[i], b[i], c[i]));
        }
    }
    #[inline(always)]
    const fn average(a: u8, b: u8) -> u8 {
        (a & b) + ((a ^ b) >> 1)
    }

    let get = |start: usize| &pixels[start..start + out.len()];
    let current = get(start);
    let left = get(start - 1);
    let (top_left, top) = (get(start - width - 1), get(start - width));
    // For the last pixel of a row this is the first one of the current row, which is what decoders use as well
    let top_right = get(start - width + 1);
    let with = |a, b, c| [current, a, b, c];
    match mode {
        1 => subtract_each(out, with(left, left, left), |a, _, _| a),
        2 => subtract_each(out, with(top, top, top), |a, _, _| a),
        3 => subtract_each(out, with(top_right, top, top), |a, _, _| a),
        4 => subtract_each(out, with(top_left, top, top), |a, _, _| a),
        5 => subtract_each(out, with(left, top_right, top), |a, b, c| {
            average(average(a, b), c)
        }),
        6 => subtract_each(out, with(left, top_left, top), |a, b, _| average(a, b)),
        7 => subtract_each(out, with(left, top, top), |a, b, _| average(a, b)),
        8 => subtract_each(out, with(top_left, top, top), |a, b, _| average(a, b)),
        9 => subtract_each(out, with(top, top_right, top), |a, b, _| average(a, b)),
        10 => {
            let (current, left) = (current.as_flattened(), left.as_flattened());
            let above = [top_left, top, top_right].map(<[Rgba]>::as_flattened);
            let len = current.len();
            let (out, left) = (&mut out.as_flattened_mut()[..len], &left[..len]);
            let [top_left, top, top_right] = above.map(|above| &above[..len]);
            for i in 0..len {
                let first = average(left[i], top_left[i]);
                let second = average(top[i], top_right[i]);
                out[i] = current[i].wrapping_sub(average(first, second));
            }
        }
        11 => {
            let difference = |a: Rgba, b: Rgba| {
                let channels = a.into_iter().zip(b);
                channels.map(|(a, b)| a.abs_diff(b) as u32).sum::<u32>()
            };
            let pixels = current.iter().zip(left).zip(top).zip(top_left);
            for (out, (((&current, &left), &top), &top_left)) in out.iter_mut().zip(pixels) {
                let is_left = difference(top, top_left) < difference(left, top_left);
                *out = subtract(current, if is_left { left } else { top });
            }
        }
        12 => subtract_each(out, with(left, top, top_left), |a, b, c| {
            (a as i16 + b as i16 - c as i16).clamp(0, 255) as u8
        }),
        13 => subtract_each(out, with(left, top, top_left), |a, b, c| {
            let average = average(a, b) as i16;
            (average + (average - c as i16) / 2).clamp(0, 255) as u8
        }),
        _ => {
            for (out, &current) in out.iter_mut().zip(current) {
                *out = subtract(current, BLACK);
            }
        }
    }
}
}

/// How many bits every value of each channel needs.
type ChannelCosts = [[u32; 4]; 256];

multiversion! {
fn find_channel_costs(pixels: &[Rgba]) -> Box<ChannelCosts> {
    let mut counts = [[0; 256]; 4];
    for pixel in pixels {
        for (counts, &value) in counts.iter_mut().zip(pixel) {
            counts[value as usize] += 1;
        }
    }
    let mut costs = Box::new([[0; 4]; 256]);
    for (channel, counts) in counts.iter().enumerate() {
        let mut out = [0; 256];
        find_costs(counts, &mut out);
        for (costs, out) in costs.iter_mut().zip(out) {
            costs[channel] = out;
        }
    }
    costs
}
}

multiversion! {
/// Adds up how far away from zero all values are.
fn sum_magnitudes(pixels: &[Rgba]) -> u32 {
    let bytes = pixels.as_flattened();
    let mut chunks = bytes.chunks_exact(16);
    let mut sum = Sum::new();
    // There are never enough of them in a block for this to overflow
    for chunk in &mut chunks {
        sum = sum.add(Bytes16::new(chunk.try_into().unwrap()).magnitude());
    }
    let rest = chunks.remainder().iter();
    sum.total() + rest.map(|&b| (b as i8).unsigned_abs() as u32).sum::<u32>()
}
}

/// Replaces pixels with the difference to a prediction, and returns the modes that were chosen for each block
/// as an image.
pub fn predict(pixels: &[Rgba], width: usize, bits: u32, is_exact: bool) -> (Vec<Rgba>, Vec<Rgba>) {
    let (blocks, differences) = predict_with(pixels, width, bits, &FAST_MODES, 0, sum_magnitudes);
    if !is_exact {
        return (blocks, differences);
    }

    let costs = find_channel_costs(&differences);
    let is_opaque = pixels.iter().fold(255, |all, pixel| all & pixel[3]) == 255;
    let change_cost = 6 * Costs::SCALE as u32;
    predict_with(pixels, width, bits, &GOOD_MODES, change_cost, |pixels| {
        if is_opaque {
            let bits = pixels.iter().map(|&[r, g, b, _]| {
                costs[r as usize][0] + costs[g as usize][1] + costs[b as usize][2]
            });
            bits.sum()
        } else {
            let bits = pixels.iter().map(|&[r, g, b, a]| {
                costs[r as usize][0]
                    + costs[g as usize][1]
                    + costs[b as usize][2]
                    + costs[a as usize][3]
            });
            bits.sum()
        }
    })
}

fn predict_with(
    pixels: &[Rgba],
    width: usize,
    bits: u32,
    modes: &[u8],
    change_cost: u32,
    get_cost: impl Fn(&[Rgba]) -> u32,
) -> (Vec<Rgba>, Vec<Rgba>) {
    let height = pixels.len() / width;
    let size = 1 << bits;
    let blocks_per_row = width.div_ceil(size);
    let mut blocks: Vec<Rgba> = Vec::with_capacity(blocks_per_row * height.div_ceil(size));
    let mut out = vec![[0; 4]; pixels.len()];

    out[0] = subtract(pixels[0], BLACK);
    for x in 1..width {
        out[x] = subtract(pixels[x], pixels[x - 1]);
    }
    let mut buffer = vec![[0; 4]; size * size];
    for top in (0..height).step_by(size) {
        let rows = top.max(1)..(top + size).min(height);
        for y in rows.clone() {
            out[y * width] = subtract(pixels[y * width], pixels[(y - 1) * width]);
        }
        for left in (0..width).step_by(size) {
            let columns = left.max(1)..(left + size).min(width);
            let near = [
                (left > 0).then(|| blocks[blocks.len() - 1][1]),
                (top > 0).then(|| blocks[blocks.len() - blocks_per_row][1]),
            ];
            let buffer = &mut buffer[..columns.len() * rows.len()];
            let mut best = (u32::MAX, near[0].unwrap_or(modes[0]));
            if !columns.is_empty() {
                for &mode in modes {
                    // Storing the modes themselves takes up space as well
                    let mut cost = if near.contains(&Some(mode)) {
                        0
                    } else {
                        change_cost
                    };
                    let lines = buffer.chunks_exact_mut(columns.len());
                    for (y, line) in rows.clone().zip(lines) {
                        subtract_prediction(mode, pixels, y * width + columns.start, width, line);
                    }
                    cost += get_cost(buffer);
                    if cost < best.0 {
                        best = (cost, mode);
                    }
                }
                for y in rows.clone() {
                    let start = y * width + columns.start;
                    let out = &mut out[start..start + columns.len()];
                    subtract_prediction(best.1, pixels, start, width, out);
                }
            }
            blocks.push([0, best.1, 0, 255]);
        }
    }
    (blocks, out)
}

#[inline(always)]
const fn scale(factor: i8, value: u8) -> u8 {
    (factor as i32 * value as i8 as i32 >> 5) as u8
}

multiversion! {
/// Subtracts parts of other channels from red and blue, and returns how much for each block as an image.
/// Returns `None` if this would not make the image smaller.
pub fn change_colors(pixels: &mut [Rgba], width: usize, bits: u32) -> Option<Vec<Rgba>> {
    /// About how many bits are needed to store a factor that is different from the one before it.
    const FACTOR_COST: u32 = 5 * Costs::SCALE as u32;

    let height = pixels.len() / width;
    let size = 1 << bits;
    let costs = find_channel_costs(pixels);
    let mut previous = [0_i8; 3];
    let mut saved = 0_i64;
    let mut block = Vec::<Rgba>::with_capacity(size * size);
    let mut blocks = Vec::new();
    for top in (0..height).step_by(size) {
        for left in (0..width).step_by(size) {
            block.clear();
            for y in top..(top + size).min(height) {
                let row = &pixels[y * width..][left..(left + size).min(width)];
                // Most of these are in areas with a single color, for which nothing can be improved
                block.extend(row.iter().filter(|pixel| pixel[..3] != [0; 3]));
            }

            let [mut sum_rr, mut sum_gg, mut sum_rg, mut sum_gb, mut sum_rb] = [0.0_f32; 5];
            for pixel in &block {
                let [r, g, b, _] = pixel.map(|value| f32::from(value as i8));
                sum_rr += r * r;
                sum_gg += g * g;
                sum_rg += r * g;
                sum_gb += g * b;
                sum_rb += r * b;
            }
            let divide = |a: f32, b: f32| if b > 0.0 { a / b } else { 0.0 };
            let to_factor = |value: f32| (value * 32.0).round() as i8;

            /// Finds a good factor by trying ones that are close to the best one so far.
            #[inline(always)]
            fn find(guesses: [i8; 2], get_cost: impl Fn(i8) -> u32) -> (i8, u32, u32) {
                let get_cost = |factor: i8| {
                    let is_same = factor == guesses[0];
                    get_cost(factor) + if is_same { 0 } else { FACTOR_COST }
                };
                let zero = get_cost(0);
                let mut best = (zero, 0);
                for guess in guesses {
                    if guess != 0 {
                        best = best.min((get_cost(guess), guess));
                    }
                }
                for step in [2, 1] {
                    let start = best.1;
                    for factor in [start.saturating_sub(step), start.saturating_add(step)] {
                        best = best.min((get_cost(factor), factor));
                    }
                }
                (best.1, best.0, zero)
            }

            let guess = to_factor(divide(sum_rg, sum_gg));
            let (g_to_r, red, red_before) = find([previous[0], guess], |factor| {
                let values = block.iter().map(|p| p[0].wrapping_sub(scale(factor, p[1])));
                values.map(|value| costs[value as usize][0]).sum()
            });

            #[allow(
                clippy::suspicious_operation_groupings,
                reason = "this is the determinant of a matrix"
            )]
            let determinant = sum_gg * sum_rr - sum_rg * sum_rg;
            let guess = to_factor(divide(sum_gb * sum_rr - sum_rb * sum_rg, determinant));
            let r_guess = to_factor(divide(sum_rb * sum_gg - sum_gb * sum_rg, determinant));
            let blue_cost = |g_to_b: i8, r_to_b: i8| {
                let values = block.iter().map(|p| {
                    p[2].wrapping_sub(scale(g_to_b, p[1]))
                        .wrapping_sub(scale(r_to_b, p[0]))
                });
                values.map(|value| costs[value as usize][2]).sum::<u32>()
            };
            let blue_before = blue_cost(0, 0);
            let (g_to_b, ..) = find([previous[1], guess], |factor| blue_cost(factor, r_guess));
            let (r_to_b, blue, _) =
                find([previous[2], r_guess], |factor| blue_cost(g_to_b, factor));

            let mut factors = [g_to_r, g_to_b, r_to_b];
            let change = (red_before as i64 - red as i64) + (blue_before as i64 - blue as i64);
            if change <= 0 {
                factors = [0; 3];
            } else {
                saved += change;
            }
            previous = factors;
            let [g_to_r, g_to_b, r_to_b] = factors.map(|factor| factor as u8);
            blocks.push([r_to_b, g_to_b, g_to_r, 255]);
        }
    }

    // The bits for each factor were subtracted already, this is for ones that are the same
    if saved < (blocks.len() as i64 + 200) * Costs::SCALE as i64 {
        return None;
    }
    let blocks_per_row = width.div_ceil(size);
    for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
        let blocks = &blocks[(y >> bits) * blocks_per_row..];
        for (row, block) in row.chunks_mut(size).zip(blocks) {
            let [r_to_b, g_to_b, g_to_r, _] = block.map(|factor| factor as i8);
            for pixel in row {
                let [r, g, b, a] = *pixel;
                let blue = b.wrapping_sub(scale(g_to_b, g));
                let blue = blue.wrapping_sub(scale(r_to_b, r));
                *pixel = [r.wrapping_sub(scale(g_to_r, g)), g, blue, a];
            }
        }
    }
    Some(blocks)
}
}
