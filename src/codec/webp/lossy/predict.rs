//! Predicts blocks from the pixels around them, and adds the difference to the actual pixels.

use crate::codec::simd::{Bytes16, Bytes8, Ints};

/// The distance between rows in [`Pixels`].
pub const STRIDE: usize = 32;
/// Where the luminance starts. There is a row above and a column to the left of every block, and 4 more
/// pixels on the upper right of this one.
pub const LUMA: usize = STRIDE + 8;
pub const CHROMA: [usize; 2] = [18 * STRIDE + 8, 18 * STRIDE + 24];

/// The pixels of a macroblock, along with everything next to it that is needed for predictions.
pub type Pixels = [u8; STRIDE * 26];

// Modes are numbered in the order that is used by the tables for their probabilities
pub const DC: u8 = 0;
pub const TRUE_MOTION: u8 = 1;
pub const VERTICAL: u8 = 2;
pub const HORIZONTAL: u8 = 3;
pub const DOWN_RIGHT: u8 = 4;
pub const VERTICAL_RIGHT: u8 = 5;
pub const DOWN_LEFT: u8 = 6;
pub const VERTICAL_LEFT: u8 = 7;
pub const HORIZONTAL_DOWN: u8 = 8;
pub const HORIZONTAL_UP: u8 = 9;

/// The pixels at the bottom of a macroblock, before any filters are applied.
#[derive(Copy, Clone, Default)]
pub struct Bottom {
    luma: [u8; 16],
    chroma: [[u8; 8]; 2],
}

impl Bottom {
    pub fn new(pixels: &Pixels) -> Self {
        Self {
            luma: *pixels[LUMA + 15 * STRIDE..].first_chunk().unwrap(),
            chroma: CHROMA.map(|start| *pixels[start + 7 * STRIDE..].first_chunk().unwrap()),
        }
    }
}

/// Sets the pixels around a macroblock.
pub fn load_neighbors(pixels: &mut Pixels, bottoms: &[Bottom], x: usize, y: usize) {
    let blocks = [(LUMA, 16), (CHROMA[0], 8), (CHROMA[1], 8)];
    for (start, size) in blocks {
        // There is one more for the corner
        for y in 0..=size {
            let start = start + y * STRIDE - STRIDE;
            pixels[start - 1] = if x > 0 { pixels[start + size - 1] } else { 129 };
        }
    }
    if y == 0 {
        for (start, size) in blocks {
            pixels[start - STRIDE - 1..][..=size].fill(127);
        }
        pixels[LUMA - STRIDE + 16..][..4].fill(127);
    } else {
        let above = &bottoms[x];
        pixels[LUMA - STRIDE..][..16].copy_from_slice(&above.luma);
        for (start, above) in CHROMA.into_iter().zip(above.chroma) {
            pixels[start - STRIDE..][..8].copy_from_slice(&above);
        }
        let upper_right: [u8; 4] = bottoms.get(x + 1).map_or([above.luma[15]; 4], |next| {
            *next.luma.first_chunk().unwrap()
        });
        pixels[LUMA - STRIDE + 16..][..4].copy_from_slice(&upper_right);
    }
    // Blocks further down also use what is above of the entire macroblock
    let upper_right: [u8; 4] = *pixels[LUMA - STRIDE + 16..].first_chunk().unwrap();
    for y in [3, 7, 11] {
        pixels[LUMA + y * STRIDE + 16..][..4].copy_from_slice(&upper_right);
    }
}

/// Predicts a square block of 8 or 16 pixels.
#[inline(always)]
pub fn predict_large<const SIZE: usize>(
    pixels: &mut Pixels,
    start: usize,
    mode: u8,
    (has_left, has_top): (bool, bool),
) {
    let top: [u8; SIZE] = *pixels[start - STRIDE..].first_chunk().unwrap();
    let left: [u8; SIZE] = std::array::from_fn(|y| pixels[start + y * STRIDE - 1]);
    let mut fill = |y: usize, row: [u8; SIZE]| {
        pixels[start + y * STRIDE..][..SIZE].copy_from_slice(&row);
    };
    match mode {
        VERTICAL => (0..SIZE).for_each(|y| fill(y, top)),
        HORIZONTAL => (0..SIZE).for_each(|y| fill(y, [left[y]; SIZE])),
        TRUE_MOTION => {
            let corner = pixels[start - STRIDE - 1];
            for (y, left) in left.into_iter().enumerate() {
                let difference = Ints::splat(left as i16 - corner as i16);
                let row = &mut pixels[start + y * STRIDE..][..SIZE];
                for (row, top) in row.chunks_exact_mut(8).zip(top.chunks_exact(8)) {
                    let top = Ints::from_bytes(Bytes8::new(top.try_into().unwrap()));
                    row.copy_from_slice(&top.add(difference).to_bytes().to_array());
                }
            }
        }
        _ => {
            let sum =
                |values: [u8; SIZE]| values.iter().map(|&value| value as usize).sum::<usize>();
            let average = match (has_left, has_top) {
                (true, true) => (sum(left) + sum(top) + SIZE) / (SIZE * 2),
                (true, false) => (sum(left) + SIZE / 2) / SIZE,
                (false, true) => (sum(top) + SIZE / 2) / SIZE,
                (false, false) => 128,
            };
            (0..SIZE).for_each(|y| fill(y, [average as u8; SIZE]));
        }
    }
}

/// Predicts a block of 4x4 pixels.
#[inline]
pub fn predict_small(pixels: &mut Pixels, start: usize, mode: u8) {
    store_small(pixels, start, &find_small_prediction(pixels, start, mode));
}

/// Replaces a block of 4x4 pixels.
#[inline(always)]
pub fn store_small(pixels: &mut Pixels, start: usize, rows: &[[u8; 4]; 4]) {
    for (y, row) in rows.iter().enumerate() {
        pixels[start + y * STRIDE..][..4].copy_from_slice(row);
    }
}

/// Returns what a block of 4x4 pixels is predicted to be.
#[inline(always)]
pub fn find_small_prediction(pixels: &Pixels, start: usize, mode: u8) -> [[u8; 4]; 4] {
    const fn average_2(a: u8, b: u8) -> u8 {
        ((a as u16 + b as u16 + 1) >> 1) as u8
    }
    const fn average_3(a: u8, b: u8, c: u8) -> u8 {
        ((a as u16 + 2 * b as u16 + c as u16 + 2) >> 2) as u8
    }

    let top: [u8; 8] = *pixels[start - STRIDE..].first_chunk().unwrap();
    let corner = pixels[start - STRIDE - 1];
    let left: [u8; 4] = std::array::from_fn(|y| pixels[start + y * STRIDE - 1]);
    // All pixels around the block, from the lower left to the upper right
    let edge = [
        left[3], left[2], left[1], left[0], corner, top[0], top[1], top[2], top[3], top[4], top[5],
        top[6], top[7],
    ];
    let mut rows = [[0; 4]; 4];
    match mode {
        DC => {
            let sum = left.iter().chain(&top[..4]).map(|&value| value as u16);
            rows = [[((sum.sum::<u16>() + 4) >> 3) as u8; 4]; 4];
        }
        TRUE_MOTION => {
            for (row, left) in rows.iter_mut().zip(left) {
                let difference = left as i16 - corner as i16;
                *row = std::array::from_fn(|x| (top[x] as i16 + difference).clamp(0, 255) as u8);
            }
        }
        VERTICAL => {
            rows = [std::array::from_fn(|x| average_3(edge[x + 4], edge[x + 5], edge[x + 6])); 4];
        }
        HORIZONTAL => {
            for (y, row) in rows.iter_mut().enumerate() {
                *row = [average_3(edge[4 - y], left[y], left[(y + 1).min(3)]); 4];
            }
        }
        DOWN_RIGHT => {
            let values: [u8; 7] =
                std::array::from_fn(|i| average_3(edge[i], edge[i + 1], edge[i + 2]));
            for (y, row) in rows.iter_mut().enumerate() {
                *row = *values[3 - y..].first_chunk().unwrap();
            }
        }
        DOWN_LEFT => {
            let values: [u8; 7] =
                std::array::from_fn(|i| average_3(top[i], top[i + 1], top[(i + 2).min(7)]));
            for (y, row) in rows.iter_mut().enumerate() {
                *row = *values[y..].first_chunk().unwrap();
            }
        }
        VERTICAL_RIGHT => {
            let two = |i: usize| average_2(edge[i], edge[i + 1]);
            let three = |i: usize| average_3(edge[i], edge[i + 1], edge[i + 2]);
            rows = [
                [two(4), two(5), two(6), two(7)],
                [three(3), three(4), three(5), three(6)],
                [three(2), two(4), two(5), two(6)],
                [three(1), three(3), three(4), three(5)],
            ];
        }
        VERTICAL_LEFT => {
            let two = |i: usize| average_2(top[i], top[i + 1]);
            let three = |i: usize| average_3(top[i], top[i + 1], top[i + 2]);
            rows = [
                [two(0), two(1), two(2), two(3)],
                [three(0), three(1), three(2), three(3)],
                [two(1), two(2), two(3), three(4)],
                [three(1), three(2), three(3), three(5)],
            ];
        }
        HORIZONTAL_DOWN => {
            let two = |i: usize| average_2(edge[i], edge[i + 1]);
            let three = |i: usize| average_3(edge[i], edge[i + 1], edge[i + 2]);
            rows = [
                [two(3), three(3), three(4), three(5)],
                [two(2), three(2), two(3), three(3)],
                [two(1), three(1), two(2), three(2)],
                [two(0), three(0), two(1), three(1)],
            ];
        }
        _ => {
            let [a, b, c, d] = left;
            rows[0] = [
                average_2(a, b),
                average_3(a, b, c),
                average_2(b, c),
                average_3(b, c, d),
            ];
            rows[1] = [rows[0][2], rows[0][3], average_2(c, d), average_3(c, d, d)];
            rows[2] = [rows[1][2], rows[1][3], d, d];
            rows[3] = [d; 4];
        }
    }
    rows
}

/// Returns every prediction of [`find_small_prediction`], which is a lot faster than finding them one by one.
#[inline(always)]
pub fn find_small_predictions(pixels: &Pixels, start: usize) -> [[[u8; 4]; 4]; 10] {
    // All pixels around the block, from the lower left to the upper right. The rest does not matter.
    let mut edge = [0; 18];
    for (y, value) in edge.iter_mut().take(4).enumerate() {
        *value = pixels[start + (3 - y) * STRIDE - 1];
    }
    edge[4..13].copy_from_slice(&pixels[start - STRIDE - 1..][..9]);
    let [d, c, .., corner] = *edge.first_chunk::<5>().unwrap();
    let left = [edge[3], edge[2], edge[1], edge[0]];
    let top: [u8; 4] = *edge[5..].first_chunk().unwrap();
    let last = edge[12];

    // The averages of each pixel with the next ones
    let load = |offset: usize| Bytes16::new(edge[offset..].first_chunk().unwrap());
    let round_up = |a: Bytes16, b: Bytes16| a.not().average(b.not()).not();
    let (a, b) = (load(0), load(1));
    let store = |values: Bytes16| {
        let mut out = [0; 16];
        out.copy_from_slice(values.to_halves().as_flattened());
        out
    };
    let two = store(round_up(a, b));
    let mut three = store(round_up(a.average(load(2)), b));
    // The last pixel is repeated, but this only applies to one of the modes
    let average = |a: u8, b: u8| ((a as u16 + 3 * b as u16 + 2) >> 2) as u8;
    three[11] = average(edge[11], last);
    let lowest = average(c, d);

    let two_at = |i: usize| -> [u8; 4] { *two[i..].first_chunk().unwrap() };
    let three_at = |i: usize| -> [u8; 4] { *three[i..].first_chunk().unwrap() };
    let mut out = [[[0; 4]; 4]; 10];
    let sum = left.iter().chain(&top).map(|&value| value as u16);
    out[DC as usize] = [[((sum.sum::<u16>() + 4) >> 3) as u8; 4]; 4];
    let above = Ints::from_bytes(Bytes8::new([
        top[0], top[1], top[2], top[3], top[0], top[1], top[2], top[3],
    ]));
    for (rows, left) in out[TRUE_MOTION as usize]
        .chunks_exact_mut(2)
        .zip(left.chunks_exact(2))
    {
        let [first, second] = [left[0], left[1]].map(|left| [left as i16 - corner as i16; 4]);
        let values = above.add(Ints::from_halves(first, second)).to_bytes();
        rows.as_flattened_mut().copy_from_slice(&values.to_array());
    }
    out[VERTICAL as usize] = [three_at(4); 4];
    out[HORIZONTAL as usize] = [[three[2]; 4], [three[1]; 4], [three[0]; 4], [lowest; 4]];
    out[DOWN_RIGHT as usize] = [three_at(3), three_at(2), three_at(1), three_at(0)];
    out[DOWN_LEFT as usize] = [three_at(5), three_at(6), three_at(7), three_at(8)];
    out[VERTICAL_RIGHT as usize] = [
        two_at(4),
        three_at(3),
        [three[2], two[4], two[5], two[6]],
        [three[1], three[3], three[4], three[5]],
    ];
    out[VERTICAL_LEFT as usize] = [
        two_at(5),
        three_at(5),
        [two[6], two[7], two[8], three[9]],
        [three[6], three[7], three[8], three[10]],
    ];
    out[HORIZONTAL_DOWN as usize] = [
        [two[3], three[3], three[4], three[5]],
        [two[2], three[2], two[3], three[3]],
        [two[1], three[1], two[2], three[2]],
        [two[0], three[0], two[1], three[1]],
    ];
    out[HORIZONTAL_UP as usize] = [
        [two[2], three[1], two[1], three[0]],
        [two[1], three[0], two[0], lowest],
        [two[0], lowest, d, d],
        [d; 4],
    ];
    out
}

/// Undoes the transform of the constant components of all blocks, and writes them to where they belong.
pub fn inverse_constants(values: &[i16; 16], blocks: &mut [[i16; 16]; 24]) {
    let mut columns = [0; 16];
    for i in 0..4 {
        let [a, b, c, d] = [0, 4, 8, 12].map(|row| values[row + i] as i32);
        let (sum_0, sum_1, difference_0, difference_1) = (a + d, b + c, a - d, b - c);
        columns[i] = sum_0 + sum_1;
        columns[4 + i] = difference_0 + difference_1;
        columns[8 + i] = sum_0 - sum_1;
        columns[12 + i] = difference_0 - difference_1;
    }
    for (y, row) in columns.chunks_exact(4).enumerate() {
        let (sum_0, sum_1) = (row[0] + 3 + row[3], row[1] + row[2]);
        let (difference_0, difference_1) = (row[0] + 3 - row[3], row[1] - row[2]);
        let results = [
            sum_0 + sum_1,
            difference_0 + difference_1,
            sum_0 - sum_1,
            difference_0 - difference_1,
        ];
        for (x, result) in results.into_iter().enumerate() {
            blocks[y * 4 + x][0] = (result >> 3) as i16;
        }
    }
}

/// Transforms the columns of two blocks at once.
#[inline(always)]
fn inverse_pass([a, b, c, d]: [Ints; 4]) -> [Ints; 4] {
    // These are `sqrt(2) * cos(pi / 8)` and `sqrt(2) * sin(pi / 8)`, where the first one has 1 subtracted
    let cos = |value: Ints| value.add(value.scale::<20_091>());
    let sin = |value: Ints| value.scale::<35_468>();
    let (even_0, even_1) = (a.add(c), a.sub(c));
    let (odd_0, odd_1) = (cos(b).add(sin(d)), sin(b).sub(cos(d)));
    [
        even_0.add(odd_0),
        even_1.add(odd_1),
        even_1.sub(odd_1),
        even_0.sub(odd_0),
    ]
}

/// Undoes the transform of two blocks that are next to each other, and adds the result to the pixels.
#[inline(always)]
pub fn add_blocks(pixels: &mut Pixels, start: usize, coefficients: &[i16; 32]) {
    let (first, second) = coefficients.split_at(16);
    let rows = std::array::from_fn(|y| {
        let row = |block: &[i16]| *block[y * 4..].first_chunk().unwrap();
        Ints::from_halves(row(first), row(second))
    });
    let columns = Ints::transpose_halves(inverse_pass(rows));
    let [first, rest @ ..] = columns;
    let [a, b, c] = rest;
    let rows = Ints::transpose_halves(inverse_pass([first.add(Ints::splat(4)), a, b, c]));
    for (y, row) in rows.into_iter().enumerate() {
        add_row(pixels, start + y * STRIDE, row.shift_right::<3>());
    }
}

/// Same as [`add_blocks`], but for blocks where everything except for the first value is zero.
#[inline(always)]
pub fn add_constants(pixels: &mut Pixels, start: usize, first: i16, second: i16) {
    let [first, second] = [first, second].map(|value| [value.wrapping_add(4) >> 3; 4]);
    let row = Ints::from_halves(first, second);
    for y in 0..4 {
        add_row(pixels, start + y * STRIDE, row);
    }
}

#[inline(always)]
fn add_row(pixels: &mut Pixels, start: usize, difference: Ints) {
    let row: &mut [u8; 8] = pixels[start..].first_chunk_mut().unwrap();
    *row = Ints::from_bytes(Bytes8::new(*row))
        .add(difference)
        .to_bytes()
        .to_array();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_small_predictions_are_equal() {
        let mut state = 1_u32;
        for i in 0..2000 {
            let pixels: Pixels = std::array::from_fn(|_| {
                state = state.wrapping_mul(0x9E37_79B9).wrapping_add(0x85EB_CA6B);
                let value = (state >> 24) as u8;
                if i % 2 == 0 {
                    value
                } else {
                    // The largest differences have to be limited
                    value % 2 * 255
                }
            });
            let all = find_small_predictions(&pixels, LUMA);
            for (mode, prediction) in (0..).zip(all) {
                let expected = find_small_prediction(&pixels, LUMA, mode);
                assert_eq!(prediction, expected, "{mode}");
            }
        }
    }
}
