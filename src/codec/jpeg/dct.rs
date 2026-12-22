//! The discrete cosine transform, which turns 8x8 pixels into frequencies and back.
//!
//! This is the algorithm by Loeffler, Ligtenberg and Moschytz with 11 multiplications, where each constant is
//! multiplied by 2^13.

use crate::codec::simd::{Bytes8, Ints};

const SCALE: i32 = 13;
/// How many additional bits of precision there are in between both passes.
const PASS_BITS: i32 = 2;

const F_0_298: i16 = 2446;
const F_0_390: i16 = 3196;
const F_0_541: i16 = 4433;
const F_0_765: i16 = 6270;
const F_0_899: i16 = 7373;
const F_1_175: i16 = 9633;
const F_1_501: i16 = 12299;
const F_1_847: i16 = 15137;
const F_1_961: i16 = 16069;
const F_2_053: i16 = 16819;
const F_2_562: i16 = 20995;
const F_3_072: i16 = 25172;

/// Transforms all columns at once. If `HALF` is set, the last 4 rows are known to be zeros.
#[inline(always)]
fn inverse_pass<const HALF: bool, const SHIFT: i32>(rows: [Ints; 8]) -> [Ints; 8] {
    let [r0, r1, r2, r3, r4, r5, r6, r7] = rows;

    let (sum, difference, low, high) = if HALF {
        let first = r0.widen::<SCALE>();
        let zero = Ints::splat(0);
        let low = r2.combine(F_0_541, zero, 0);
        (first, first, low, r2.combine(F_0_541 + F_0_765, zero, 0))
    } else {
        (
            r0.add(r4).widen::<SCALE>(),
            r0.sub(r4).widen::<SCALE>(),
            r2.combine(F_0_541, r6, F_0_541 - F_1_847),
            r2.combine(F_0_541 + F_0_765, r6, F_0_541),
        )
    };
    let (even_0, even_3) = (sum.add(high), sum.sub(high));
    let (even_1, even_2) = (difference.add(low), difference.sub(low));

    let (odd_a, odd_b) = if HALF {
        (r3, r1)
    } else {
        (r7.add(r3), r5.add(r1))
    };
    let a = odd_a.combine(F_1_175 - F_1_961, odd_b, F_1_175);
    let b = odd_a.combine(F_1_175, odd_b, F_1_175 - F_0_390);
    let (odd_0, odd_1, odd_2, odd_3) = if HALF {
        let zero = Ints::splat(0);
        (
            r1.combine(-F_0_899, zero, 0),
            r3.combine(-F_2_562, zero, 0),
            r3.combine(F_3_072 - F_2_562, zero, 0),
            r1.combine(F_1_501 - F_0_899, zero, 0),
        )
    } else {
        (
            r7.combine(F_0_298 - F_0_899, r1, -F_0_899),
            r5.combine(F_2_053 - F_2_562, r3, -F_2_562),
            r5.combine(-F_2_562, r3, F_3_072 - F_2_562),
            r7.combine(-F_0_899, r1, F_1_501 - F_0_899),
        )
    };
    let (odd_0, odd_1) = (odd_0.add(a), odd_1.add(b));
    let (odd_2, odd_3) = (odd_2.add(a), odd_3.add(b));

    [
        even_0.add(odd_3).narrow::<SHIFT>(),
        even_1.add(odd_2).narrow::<SHIFT>(),
        even_2.add(odd_1).narrow::<SHIFT>(),
        even_3.add(odd_0).narrow::<SHIFT>(),
        even_3.sub(odd_0).narrow::<SHIFT>(),
        even_2.sub(odd_1).narrow::<SHIFT>(),
        even_1.sub(odd_2).narrow::<SHIFT>(),
        even_0.sub(odd_3).narrow::<SHIFT>(),
    ]
}

/// Turns frequencies into pixels. `HALF` can be set if all of them are zero, except for the ones in the first 4
/// rows and columns.
#[inline(always)]
pub fn inverse<const HALF: bool>(rows: [Ints; 8]) -> [Bytes8; 8] {
    // The second pass also divides by 8, as each pass results in values that are sqrt(8) times too large
    let columns = Ints::transpose(inverse_pass::<HALF, { SCALE - PASS_BITS }>(rows));
    let columns = inverse_pass::<HALF, { SCALE + PASS_BITS + 3 }>(columns);
    let middle = Ints::splat(128);
    Ints::transpose(columns).map(|row| row.add(middle).to_bytes())
}

/// Transforms all columns at once.
#[inline(always)]
fn forward_pass<const EVEN_SHIFT: i32, const SHIFT: i32>(rows: [Ints; 8]) -> [Ints; 8] {
    let [r0, r1, r2, r3, r4, r5, r6, r7] = rows;
    let (sum_0, sum_1, sum_2, sum_3) = (r0.add(r7), r1.add(r6), r2.add(r5), r3.add(r4));
    let (odd_0, odd_1, odd_2, odd_3) = (r3.sub(r4), r2.sub(r5), r1.sub(r6), r0.sub(r7));

    let (even_0, even_3) = (sum_0.add(sum_3), sum_0.sub(sum_3));
    let (even_1, even_2) = (sum_1.add(sum_2), sum_1.sub(sum_2));

    let (odd_a, odd_b) = (odd_0.add(odd_2), odd_1.add(odd_3));
    let a = odd_a.combine(F_1_175 - F_1_961, odd_b, F_1_175);
    let b = odd_a.combine(F_1_175, odd_b, F_1_175 - F_0_390);

    [
        even_0.add(even_1).round_shift::<EVEN_SHIFT>(),
        odd_0
            .combine(-F_0_899, odd_3, F_1_501 - F_0_899)
            .add(b)
            .narrow::<SHIFT>(),
        even_2
            .combine(F_0_541, even_3, F_0_541 + F_0_765)
            .narrow::<SHIFT>(),
        odd_1
            .combine(-F_2_562, odd_2, F_3_072 - F_2_562)
            .add(a)
            .narrow::<SHIFT>(),
        even_0.sub(even_1).round_shift::<EVEN_SHIFT>(),
        odd_1
            .combine(F_2_053 - F_2_562, odd_2, -F_2_562)
            .add(b)
            .narrow::<SHIFT>(),
        even_2
            .combine(F_0_541 - F_1_847, even_3, F_0_541)
            .narrow::<SHIFT>(),
        odd_0
            .combine(F_0_298 - F_0_899, odd_3, -F_0_899)
            .add(a)
            .narrow::<SHIFT>(),
    ]
}

/// Turns pixels into frequencies, which are multiplied by 8.
#[inline(always)]
pub fn forward(rows: [Bytes8; 8]) -> [Ints; 8] {
    let middle = Ints::splat(128);
    // The values need to be larger for the first pass to be precise enough, which the second one undoes
    let rows = rows.map(|row| Ints::from_bytes(row).sub(middle).shift_left::<PASS_BITS>());
    let columns = Ints::transpose(forward_pass::<0, SCALE>(rows));
    Ints::transpose(forward_pass::<PASS_BITS, { SCALE + PASS_BITS }>(columns))
}

/// Returns the value of all pixels if there is only the first frequency, which is the average.
#[inline(always)]
pub fn inverse_average(value: i16) -> u8 {
    (((value as i32 + 4) >> 3) + 128).clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn exact(block: &[i16; 64]) -> [f64; 64] {
        let scale = |i| if i == 0 { 0.5_f64.sqrt() } else { 1.0 };
        std::array::from_fn(|i| {
            let mut sum = 0.0;
            for (j, &value) in block.iter().enumerate() {
                let (u, v) = (j % 8, j / 8);
                let angle = |x: usize, u: usize| ((2 * x + 1) * u) as f64 * PI / 16.0;
                sum += value as f64
                    * scale(u)
                    * scale(v)
                    * angle(i % 8, u).cos()
                    * angle(i / 8, v).cos();
            }
            sum / 4.0 + 128.0
        })
    }

    #[test]
    fn test_inverse() {
        let mut state = 1_u32;
        for count in 0..300 {
            let mut block = [0_i16; 64];
            for i in 0..=count % 20 {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let index = (state >> 8) as usize % 64;
                let index = if count % 2 == 0 {
                    index & 0b011_011
                } else {
                    index
                };
                block[index] = (state >> 16) as i16 % (600 / (i + 1));
            }
            let expected = exact(&block);
            let load = |i: usize| Ints::new(block[i * 8..].first_chunk().unwrap());
            let mut results = vec![inverse::<false>(std::array::from_fn(load))];
            if count % 2 == 0 {
                results.push(inverse::<true>(std::array::from_fn(load)));
            }
            for result in results {
                for (i, value) in result
                    .map(Bytes8::to_array)
                    .concat()
                    .into_iter()
                    .enumerate()
                {
                    let expected = expected[i].clamp(0.0, 255.0);
                    assert!((value as f64 - expected).abs() < 1.0, "{value} {expected}");
                }
            }
        }
    }

    #[test]
    fn test_forward() {
        let mut state = 1_u32;
        for i in 0..200 {
            let pixels: [[u8; 8]; 8] = std::array::from_fn(|_| {
                std::array::from_fn(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // The first ones are only made up of the smallest and largest values
                    if i < 20 {
                        (state >> 31) as u8 * 255
                    } else {
                        (state >> 24) as u8
                    }
                })
            });
            let result = forward(pixels.map(Bytes8::new))
                .map(Ints::to_array)
                .concat();
            for (index, value) in result.into_iter().enumerate() {
                let mut unit = [0; 64];
                unit[index] = 1;
                let weights = exact(&unit);
                let expected = weights
                    .into_iter()
                    .zip(pixels.concat())
                    .map(|(weight, pixel)| (weight - 128.0) * (pixel as f64 - 128.0))
                    .sum::<f64>()
                    * 8.0;
                assert!((value as f64 - expected).abs() < 2.5, "{value} {expected}");
            }
        }
    }
}
