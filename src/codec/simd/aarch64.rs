//! Operations using NEON, which is always available.

#![allow(
    unused_unsafe,
    reason = "most of these are only unsafe in older versions of Rust"
)]

#[allow(clippy::wildcard_imports)]
use std::arch::aarch64::*;

#[derive(Copy, Clone)]
pub struct Bytes8(uint8x8_t);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes8 {
    /// Uses a single pixel, where it does not matter what the other bytes are.
    #[inline(always)]
    pub fn from_pixel(pixel: [u8; 4]) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vreinterpret_u8_u32(vdup_n_u32(u32::from_le_bytes(pixel))) })
    }

    /// Returns the first pixel.
    #[inline(always)]
    pub fn to_pixel(self) -> [u8; 4] {
        // SAFETY: NEON is always available
        unsafe { vget_lane_u32::<0>(vreinterpret_u32_u8(self.0)) }.to_le_bytes()
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqadd_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn saturating_sub(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqsub_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vshr_n_u8::<1>(self.0) })
    }

    /// Returns the pixel on the left if the ones above are more similar to each other than the ones on the
    /// left are, or the one above otherwise.
    #[inline(always)]
    pub fn select_pixel(left: Self, top: Self, top_left: Self) -> Self {
        // SAFETY: NEON is always available
        unsafe {
            let sum = |a, b| vpaddl_u16(vpaddl_u8(vabd_u8(a, b)));
            let is_left = vclt_u32(sum(top.0, top_left.0), sum(left.0, top_left.0));
            Self(vbsl_u8(vreinterpret_u8_u32(is_left), left.0, top.0))
        }
    }

    #[inline(always)]
    pub fn new(bytes: [u8; 8]) -> Self {
        // SAFETY: NEON is always available, and there are 8 bytes to read
        Self(unsafe { vld1_u8(bytes.as_ptr()) })
    }

    #[inline(always)]
    pub fn to_array(self) -> [u8; 8] {
        // SAFETY: both are 8 bytes that can have any value
        unsafe { std::mem::transmute(self.0) }
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vadd_u8(self.0, other.0) })
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vhadd_u8(self.0, other.0) })
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vcge_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vand_u8(self.0, other.0) })
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vbsl_u8(self.0, first.0, second.0) })
    }
}

#[derive(Copy, Clone)]
pub struct Bytes16(uint8x16_t);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes16 {
    #[inline(always)]
    pub fn from_halves(first: [u8; 8], second: [u8; 8]) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vcombine_u8(Bytes8::new(first).0, Bytes8::new(second).0) })
    }

    #[inline(always)]
    pub fn to_halves(self) -> [[u8; 8]; 2] {
        // SAFETY: both are 16 bytes that can have any value
        unsafe { std::mem::transmute(self.0) }
    }

    #[inline(always)]
    pub fn splat(value: u8) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vdupq_n_u8(value) })
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqaddq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn max(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vmaxq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vandq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn not(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vmvnq_u8(self.0) })
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vshrq_n_u8::<1>(self.0) })
    }

    /// Subtracts 128, so that values are between -128 and 127.
    #[inline(always)]
    pub fn to_signed(self) -> Signed16 {
        // SAFETY: NEON is always available
        Signed16(unsafe { vreinterpretq_s8_u8(veorq_u8(self.0, vdupq_n_u8(128))) })
    }

    /// Swaps the rows and columns of two blocks of 8x8 bytes, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 8]) -> [Self; 8] {
        // SAFETY: NEON is always available
        unsafe {
            let [a, b, c, d, e, f, g, h] = rows.map(|row| row.0);
            let pair = |a, b| {
                let (a, b) = (vtrn1q_u8(a, b), vtrn2q_u8(a, b));
                (vreinterpretq_u16_u8(a), vreinterpretq_u16_u8(b))
            };
            let ((a, b), (c, d), (e, f), (g, h)) = (pair(a, b), pair(c, d), pair(e, f), pair(g, h));
            let pair = |a, b| {
                let (a, b) = (vtrn1q_u16(a, b), vtrn2q_u16(a, b));
                (vreinterpretq_u32_u16(a), vreinterpretq_u32_u16(b))
            };
            let ((a, c), (b, d), (e, g), (f, h)) = (pair(a, c), pair(b, d), pair(e, g), pair(f, h));
            let pair = |a, b| {
                let (a, b) = (vtrn1q_u32(a, b), vtrn2q_u32(a, b));
                (Self(vreinterpretq_u8_u32(a)), Self(vreinterpretq_u8_u32(b)))
            };
            let ((a, e), (b, f), (c, g), (d, h)) = (pair(a, e), pair(b, f), pair(c, g), pair(d, h));
            [a, b, c, d, e, f, g, h]
        }
    }

    #[inline(always)]
    pub fn new(bytes: &[u8; 16]) -> Self {
        // SAFETY: NEON is always available, and there are 16 bytes to read
        Self(unsafe { vld1q_u8(bytes.as_ptr()) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vsubq_u8(self.0, other.0) })
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vhaddq_u8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn abs_diff(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vabdq_u8(self.0, other.0) })
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vcgeq_u8(self.0, other.0) })
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vbslq_u8(self.0, first.0, second.0) })
    }

    /// Returns how far away each byte is from 0, where values above 127 are negative.
    #[inline(always)]
    pub fn magnitude(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vreinterpretq_u8_s8(vabsq_s8(vreinterpretq_s8_u8(self.0))) })
    }
}

#[derive(Copy, Clone)]
pub struct Sum(uint16x8_t);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Sum {
    #[inline(always)]
    pub fn new() -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vdupq_n_u16(0) })
    }

    /// Adds all of the bytes. This can be called 128 times before it could overflow.
    #[inline(always)]
    pub fn add(self, bytes: Bytes16) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vpadalq_u8(self.0, bytes.0) })
    }

    #[inline(always)]
    pub fn total(self) -> u32 {
        // SAFETY: NEON is always available
        unsafe { vaddlvq_u16(self.0) }
    }
}

/// 8 signed integers with 16 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Ints(int16x8_t);

impl Ints {
    #[inline(always)]
    pub fn from_halves(first: [i16; 4], second: [i16; 4]) -> Self {
        // SAFETY: NEON is always available, and there are 4 integers to read from both
        Self(unsafe { vcombine_s16(vld1_s16(first.as_ptr()), vld1_s16(second.as_ptr())) })
    }

    /// Returns the sum of `self * other`.
    #[inline(always)]
    pub fn sum_of_products(self, other: Self) -> i32 {
        // SAFETY: NEON is always available
        unsafe {
            let low = vmull_s16(vget_low_s16(self.0), vget_low_s16(other.0));
            vaddvq_s32(vmlal_high_s16(low, self.0, other.0))
        }
    }

    /// Returns the sums of the first and of the last 4 values.
    #[inline(always)]
    pub fn sum_halves(self) -> [i32; 2] {
        // SAFETY: NEON is always available
        unsafe {
            [
                vaddlv_s16(vget_low_s16(self.0)),
                vaddlv_s16(vget_high_s16(self.0)),
            ]
        }
    }

    /// Limits the result to what fits.
    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqaddq_s16(self.0, other.0) })
    }

    /// Returns `self * FACTOR >> 16`. The factor has to be even if it does not fit into an [`i16`].
    #[inline(always)]
    pub fn scale<const FACTOR: i32>(self) -> Self {
        const { assert!(FACTOR >= 0 && FACTOR < 1 << 16 && (FACTOR < 1 << 15 || FACTOR % 2 == 0)) }
        // SAFETY: NEON is always available
        Self(unsafe {
            // This multiplies by twice as much as the factor
            if FACTOR % 2 == 0 {
                vqdmulhq_n_s16(self.0, (FACTOR / 2) as i16)
            } else {
                vshrq_n_s16::<1>(vqdmulhq_n_s16(self.0, FACTOR as i16))
            }
        })
    }

    /// Swaps the rows and columns of two blocks of 4x4 integers, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 4]) -> [Self; 4] {
        // SAFETY: NEON is always available
        unsafe {
            let [a, b, c, d] = rows.map(|row| row.0);
            let pair = |a, b| {
                let (a, b) = (vtrn1q_s16(a, b), vtrn2q_s16(a, b));
                (vreinterpretq_s32_s16(a), vreinterpretq_s32_s16(b))
            };
            let ((a, b), (c, d)) = (pair(a, b), pair(c, d));
            let [a, b, c, d] = [
                vtrn1q_s32(a, c),
                vtrn1q_s32(b, d),
                vtrn2q_s32(a, c),
                vtrn2q_s32(b, d),
            ];
            [a, b, c, d].map(|row| Self(vreinterpretq_s16_s32(row)))
        }
    }

    #[inline(always)]
    pub fn new(values: &[i16; 8]) -> Self {
        // SAFETY: NEON is always available, and there are 8 values to read
        Self(unsafe { vld1q_s16(values.as_ptr()) })
    }

    #[inline(always)]
    pub fn splat(value: i16) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vdupq_n_s16(value) })
    }

    #[inline(always)]
    pub fn from_bytes(bytes: Bytes8) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vreinterpretq_s16_u16(vmovl_u8(bytes.0)) })
    }

    #[inline(always)]
    pub fn to_array(self) -> [i16; 8] {
        // SAFETY: both are 16 bytes that can have any value
        unsafe { std::mem::transmute(self.0) }
    }

    /// Limits every value to what fits into a byte.
    #[inline(always)]
    pub fn to_bytes(self) -> Bytes8 {
        // SAFETY: NEON is always available
        Bytes8(unsafe { vqmovun_s16(self.0) })
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vaddq_s16(self.0, other.0) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vsubq_s16(self.0, other.0) })
    }

    /// Multiplies all values, and only keeps the lower half of the result.
    #[inline(always)]
    pub fn mul(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vmulq_s16(self.0, other.0) })
    }

    /// Returns `self * factor * 2 >> 16`. The factor must be less than 2^14.
    #[inline(always)]
    pub fn mul_high(self, factor: i16) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqdmulhq_n_s16(self.0, factor) })
    }

    #[inline(always)]
    pub fn shift_left<const N: i32>(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vshlq_n_s16::<N>(self.0) })
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vshrq_n_s16::<N>(self.0) })
    }

    #[inline(always)]
    pub fn abs(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vabsq_s16(self.0) })
    }

    /// Changes the sign of values wherever the other one is negative.
    #[inline(always)]
    pub fn copy_sign(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        unsafe {
            let sign = vshrq_n_s16::<15>(other.0);
            Self(vsubq_s16(veorq_s16(self.0, sign), sign))
        }
    }

    /// Multiplies everything as unsigned integers, and only keeps the upper half of the result.
    #[inline(always)]
    pub fn mul_high_unsigned(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        unsafe {
            let (a, b) = (
                vreinterpretq_u16_s16(self.0),
                vreinterpretq_u16_s16(other.0),
            );
            let low = vmull_u16(vget_low_u16(a), vget_low_u16(b));
            let high = vmull_high_u16(a, b);
            let (low, high) = (vreinterpretq_u16_u32(low), vreinterpretq_u16_u32(high));
            Self(vreinterpretq_s16_u16(vuzp2q_u16(low, high)))
        }
    }

    /// Divides everything by `1 << N` and rounds to the nearest value.
    #[inline(always)]
    pub fn round_shift<const N: i32>(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vrshlq_s16(self.0, vdupq_n_s16(-N as i16)) })
    }

    /// Returns `self * a + other * b` without losing any precision.
    #[inline(always)]
    pub fn combine(self, a: i16, other: Self, b: i16) -> Wide {
        // SAFETY: NEON is always available
        unsafe {
            let low = vmull_n_s16(vget_low_s16(self.0), a);
            let high = vmull_high_n_s16(self.0, a);
            Wide(
                vmlal_n_s16(low, vget_low_s16(other.0), b),
                vmlal_high_n_s16(high, other.0, b),
            )
        }
    }

    /// Returns `self << N` without losing any precision.
    #[inline(always)]
    pub fn widen<const N: i32>(self) -> Wide {
        // SAFETY: NEON is always available
        unsafe {
            Wide(
                vshll_n_s16::<N>(vget_low_s16(self.0)),
                vshll_high_n_s16::<N>(self.0),
            )
        }
    }

    /// Swaps rows and columns.
    #[inline(always)]
    pub fn transpose(rows: [Self; 8]) -> [Self; 8] {
        // SAFETY: NEON is always available
        unsafe {
            let [a, b, c, d, e, f, g, h] = rows.map(|row| row.0);
            let pairs = |a, b| {
                let (low, high) = (vtrn1q_s16(a, b), vtrn2q_s16(a, b));
                (vreinterpretq_s32_s16(low), vreinterpretq_s32_s16(high))
            };
            let ((ab_0, ab_1), (cd_0, cd_1)) = (pairs(a, b), pairs(c, d));
            let ((ef_0, ef_1), (gh_0, gh_1)) = (pairs(e, f), pairs(g, h));
            let quads = |a, b| {
                let (low, high) = (vtrn1q_s32(a, b), vtrn2q_s32(a, b));
                (vreinterpretq_s64_s32(low), vreinterpretq_s64_s32(high))
            };
            let ((top_0, top_2), (top_1, top_3)) = (quads(ab_0, cd_0), quads(ab_1, cd_1));
            let ((low_0, low_2), (low_1, low_3)) = (quads(ef_0, gh_0), quads(ef_1, gh_1));
            [
                vtrn1q_s64(top_0, low_0),
                vtrn1q_s64(top_1, low_1),
                vtrn1q_s64(top_2, low_2),
                vtrn1q_s64(top_3, low_3),
                vtrn2q_s64(top_0, low_0),
                vtrn2q_s64(top_1, low_1),
                vtrn2q_s64(top_2, low_2),
                vtrn2q_s64(top_3, low_3),
            ]
            .map(|row| Self(vreinterpretq_s16_s64(row)))
        }
    }
}

/// 8 signed integers with 32 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Wide(int32x4_t, int32x4_t);

impl Wide {
    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        unsafe { Self(vaddq_s32(self.0, other.0), vaddq_s32(self.1, other.1)) }
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        unsafe { Self(vsubq_s32(self.0, other.0), vsubq_s32(self.1, other.1)) }
    }

    /// Divides everything by `1 << N` and rounds to the nearest value. The result is limited to 16 bits.
    #[inline(always)]
    pub fn narrow<const N: i32>(self) -> Ints {
        // There is an instruction that does both at once, but it does not support shifting by more than 16
        // SAFETY: NEON is always available
        unsafe {
            let (low, high) = (vrshrq_n_s32::<N>(self.0), vrshrq_n_s32::<N>(self.1));
            Ints(vqmovn_high_s32(vqmovn_s32(low), high))
        }
    }
}

/// Writes 8 pixels with 3 channels each.
#[inline(always)]
pub fn interleave(channels: [Bytes8; 3], out: &mut [u8; 24]) {
    let [a, b, c] = channels;
    // SAFETY: NEON is always available, and there is enough space
    unsafe { vst3_u8(out.as_mut_ptr(), uint8x8x3_t(a.0, b.0, c.0)) }
}

/// Reads 8 pixels with 3 channels each.
#[inline(always)]
pub fn deinterleave(pixels: &[u8; 24]) -> [Bytes8; 3] {
    // SAFETY: NEON is always available, and there is enough to read
    let uint8x8x3_t(a, b, c) = unsafe { vld3_u8(pixels.as_ptr()) };
    [Bytes8(a), Bytes8(b), Bytes8(c)]
}

/// Reads the first 3 channels of 8 pixels with 4 channels each.
#[inline(always)]
pub fn deinterleave_4(pixels: &[u8; 32]) -> [Bytes8; 3] {
    // SAFETY: NEON is always available, and there is enough to read
    let uint8x8x4_t(a, b, c, _) = unsafe { vld4_u8(pixels.as_ptr()) };
    [Bytes8(a), Bytes8(b), Bytes8(c)]
}

/// Returns a bit for each value that is not zero, starting from the least significant one.
#[inline(always)]
pub fn nonzero_mask(rows: &[Ints; 8]) -> u64 {
    // SAFETY: NEON is always available, and there are 16 bytes to read
    unsafe {
        let bits = vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
        let pair = |i: usize| {
            let a = vmovn_u16(vtstq_s16(rows[i].0, rows[i].0));
            let mask = vmovn_high_u16(a, vtstq_s16(rows[i + 1].0, rows[i + 1].0));
            vandq_u8(mask, bits)
        };
        // Adding all bytes of a row combines their bits, as every one of them is different
        let (a, b) = (vpaddq_u8(pair(0), pair(2)), vpaddq_u8(pair(4), pair(6)));
        let sum = vpaddq_u8(a, b);
        vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(sum, sum)))
    }
}

/// Same as [`nonzero_mask`], but for only 16 values.
#[inline(always)]
pub fn nonzero_mask_16(first: Ints, second: Ints) -> u16 {
    // SAFETY: NEON is always available, and there are 8 integers to read
    unsafe {
        let bits = vld1q_u16([1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
        let mask = |values: Ints| vaddvq_u16(vandq_u16(vtstq_s16(values.0, values.0), bits));
        mask(first) | mask(second) << 8
    }
}

/// 16 bytes that can be negative. Everything is limited to what fits into them.
#[derive(Copy, Clone)]
pub struct Signed16(int8x16_t);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Signed16 {
    #[inline(always)]
    pub fn splat(value: i8) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vdupq_n_s8(value) })
    }

    /// The inverse of [`Bytes16::to_signed`].
    #[inline(always)]
    pub fn to_unsigned(self) -> Bytes16 {
        // SAFETY: NEON is always available
        Bytes16(unsafe { veorq_u8(vreinterpretq_u8_s8(self.0), vdupq_n_u8(128)) })
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqaddq_s8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vqsubq_s8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn and(self, mask: Bytes16) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vandq_s8(self.0, vreinterpretq_s8_u8(mask.0)) })
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        // SAFETY: NEON is always available
        Self(unsafe { vshrq_n_s8::<N>(self.0) })
    }

    /// Multiplies this by 27, 18 and 9, then divides it by 128, where 0.5 is rounded down.
    #[inline(always)]
    pub fn spread(self) -> [Self; 3] {
        // SAFETY: NEON is always available
        unsafe {
            let nine = vdupq_n_s8(9);
            let low = vmull_s8(vget_low_s8(self.0), vget_low_s8(nine));
            let high = vmull_high_s8(self.0, nine);
            let half = vdupq_n_s16(63);
            let mut sums = (half, half);
            let mut out = [Self(nine); 3];
            for out in out.iter_mut().rev() {
                sums = (vaddq_s16(sums.0, low), vaddq_s16(sums.1, high));
                *out = Self(vcombine_s8(
                    vshrn_n_s16::<7>(sums.0),
                    vshrn_n_s16::<7>(sums.1),
                ));
            }
            out
        }
    }
}
