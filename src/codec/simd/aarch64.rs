//! Operations using NEON, which is always available.

#![allow(
    unused_unsafe,
    reason = "most of these are only unsafe in older versions of Rust"
)]

use std::arch::aarch64::*;

#[derive(Copy, Clone)]
pub struct Bytes8(uint8x8_t);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes8 {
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
