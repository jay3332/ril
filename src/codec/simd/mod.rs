//! The few vector operations that the compiler does not come up with on its own.
//!
//! These only use instructions that every processor of an architecture has, so nothing has to be detected.

// What is used depends on the enabled features, and arithmetic operators would hide that these wrap around
#![allow(dead_code, clippy::should_implement_trait, clippy::new_without_default)]

#[cfg(target_arch = "aarch64")]
mod aarch64;
#[cfg(any(test, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
mod fallback;
#[cfg(target_arch = "x86_64")]
mod x86_64;

#[cfg(target_arch = "aarch64")]
pub use aarch64::*;
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub use fallback::*;
#[cfg(target_arch = "x86_64")]
pub use x86_64::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_operations() {
        for a in 0..=255_u8 {
            for b in 0..=255_u8 {
                let c = a.wrapping_mul(31) ^ b;
                let [x, y, z] = [a, b, c].map(|value| Bytes8::new([value; 8]));
                assert_eq!(x.add(y).to_array(), [a.wrapping_add(b); 8]);
                assert_eq!(
                    x.average(y).to_array(),
                    [((a as u16 + b as u16) / 2) as u8; 8]
                );
                assert_eq!(x.at_least(y).to_array(), [if a >= b { 255 } else { 0 }; 8]);
                assert_eq!(x.and(y).to_array(), [a & b; 8]);
                assert_eq!(x.select(y, z).to_array(), [a & b | !a & c; 8]);
            }
        }
        for a in 0..=255_u8 {
            for b in 0..=255_u8 {
                let c = a.wrapping_mul(31) ^ b;
                let [x, y, z] = [a, b, c].map(|value| Bytes16::new(&[value; 16]));
                let get = |bytes| Sum::new().add(bytes).total();
                assert_eq!(get(x.sub(y)), a.wrapping_sub(b) as u32 * 16);
                assert_eq!(get(x.average(y)), (a as u32 + b as u32) / 2 * 16);
                assert_eq!(get(x.abs_diff(y)), a.abs_diff(b) as u32 * 16);
                assert_eq!(get(x.at_least(y)), if a >= b { 255 * 16 } else { 0 });
                assert_eq!(get(x.select(y, z)), (a & b | !a & c) as u32 * 16);
                assert_eq!(get(x.magnitude()), (a as i8).unsigned_abs() as u32 * 16);
            }
        }
        let full = (0..128).fold(Sum::new(), |sum, _| sum.add(Bytes16::new(&[255; 16])));
        assert_eq!(full.total(), 128 * 16 * 255);

        let bytes = [1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(Bytes8::new(bytes).to_array(), bytes);
    }

    fn numbers(seed: u32) -> [i16; 8] {
        std::array::from_fn(|i| {
            let value = (seed * 8 + i as u32 + 1).wrapping_mul(0x9E37_79B9);
            let value = (value ^ value >> 15).wrapping_mul(0x85EB_CA6B);
            // The largest values are the ones that are easy to get wrong
            match value >> 29 {
                0 => i16::MIN,
                1 => i16::MAX,
                2 => (value as i16) >> 8,
                _ => value as i16,
            }
        })
    }

    #[test]
    fn test_ints() {
        for seed in 0..2000 {
            let (a, b) = (numbers(seed * 2), numbers(seed * 2 + 1));
            macro_rules! check {
                (|$a:ident, $b:ident| $result:expr) => {{
                    let native = {
                        let ($a, $b) = (Ints::new(&a), Ints::new(&b));
                        $result
                    };
                    let expected = {
                        use fallback::Ints;
                        let ($a, $b) = (Ints::new(&a), Ints::new(&b));
                        $result
                    };
                    assert_eq!(native.to_array(), expected.to_array(), "{a:?} {b:?}");
                }};
            }
            check!(|a, b| a.add(b));
            check!(|a, b| a.sub(b));
            check!(|a, b| a.mul(b));
            check!(|a, _b| a.mul_high(11485));
            check!(|a, _b| a.shift_left::<3>());
            check!(|a, _b| a.shift_right::<3>());
            check!(|a, _b| a.to_bytes());
            check!(|a, _b| a.abs());
            check!(|a, b| a.copy_sign(b));
            check!(|a, b| a.mul_high_unsigned(b));
            check!(|a, _b| a.shift_right::<2>().round_shift::<0>());
            check!(|a, _b| a.shift_right::<2>().round_shift::<2>());
            check!(|a, b| a
                .shift_right::<1>()
                .combine(20995, b.shift_right::<1>(), -9633)
                .narrow::<13>());
            check!(|a, b| a
                .shift_right::<2>()
                .widen::<13>()
                .add(b.shift_right::<3>().widen::<11>())
                .narrow::<11>());
            check!(|a, b| a
                .shift_right::<2>()
                .widen::<13>()
                .sub(b.shift_right::<3>().widen::<11>())
                .narrow::<18>());

            // The sum of the products has to fit
            let half = |values: [i16; 8]| values.map(|value| value / 4);
            let (a, b) = (half(a), half(b));
            let (x, y) = (Ints::new(&a), Ints::new(&b));
            let (x_2, y_2) = (fallback::Ints::new(&a), fallback::Ints::new(&b));
            assert_eq!(x.sum_of_products(y), x_2.sum_of_products(y_2));
            assert_eq!(x.sum_halves(), x_2.sum_halves());
            let (x, y) = (x.shift_right::<13>(), y.shift_right::<13>());
            let (x_2, y_2) = (x_2.shift_right::<13>(), y_2.shift_right::<13>());
            assert_eq!(nonzero_mask_16(x, y), fallback::nonzero_mask_16(x_2, y_2));
        }

        let rows: [[i16; 8]; 8] =
            std::array::from_fn(|y| std::array::from_fn(|x| (y * 8 + x) as i16));
        let columns = Ints::transpose(rows.map(|row| Ints::new(&row)));
        for (x, column) in columns.into_iter().enumerate() {
            assert_eq!(column.to_array(), rows.map(|row| row[x]));
        }

        let pixels: [u8; 24] = std::array::from_fn(|i| i as u8);
        let channels = deinterleave(&pixels);
        assert_eq!(channels[1].to_array(), [1, 4, 7, 10, 13, 16, 19, 22]);
        assert_eq!(
            Ints::from_bytes(channels[2]).to_array(),
            [2, 5, 8, 11, 14, 17, 20, 23]
        );
        let pixels_4: [u8; 32] = std::array::from_fn(|i| i as u8);
        let channels_4 = deinterleave_4(&pixels_4);
        assert_eq!(channels_4[2].to_array(), [2, 6, 10, 14, 18, 22, 26, 30]);
        for seed in 0..100 {
            let mask = numbers(seed);
            let rows = std::array::from_fn(|y| {
                let mut row = numbers(seed + y as u32);
                for (x, value) in row.iter_mut().enumerate() {
                    *value = value.wrapping_mul(mask[y] >> x & 1);
                }
                row
            });
            let expected = fallback::nonzero_mask(&rows.map(|row| fallback::Ints::new(&row)));
            assert_eq!(nonzero_mask(&rows.map(|row| Ints::new(&row))), expected);
        }
        let mut out = [0; 24];
        interleave(channels, &mut out);
        assert_eq!(out, pixels);
    }
}
