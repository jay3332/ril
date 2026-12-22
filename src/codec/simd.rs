//! The few vector operations that the compiler does not come up with on its own.
//!
//! These only use instructions that every processor of an architecture has, so nothing has to be detected.

#[cfg(target_arch = "aarch64")]
use std::arch::aarch64::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

/// 8 bytes that are operated on at once.
#[cfg(target_arch = "aarch64")]
#[derive(Copy, Clone)]
pub struct Bytes8(uint8x8_t);

#[cfg(target_arch = "aarch64")]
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

/// 8 bytes that are operated on at once.
#[cfg(target_arch = "x86_64")]
#[derive(Copy, Clone)]
pub struct Bytes8(__m128i);

#[cfg(target_arch = "x86_64")]
#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes8 {
    #[inline(always)]
    pub fn new(bytes: [u8; 8]) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_cvtsi64_si128(i64::from_le_bytes(bytes)) })
    }

    #[inline(always)]
    pub fn to_array(self) -> [u8; 8] {
        // SAFETY: SSE2 is always available
        unsafe { _mm_cvtsi128_si64(self.0) }.to_le_bytes()
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_add_epi8(self.0, other.0) })
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe {
            // The instruction rounds up, which is only different if the sum is odd
            let odd = _mm_and_si128(_mm_xor_si128(self.0, other.0), _mm_set1_epi8(1));
            _mm_sub_epi8(_mm_avg_epu8(self.0, other.0), odd)
        })
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_cmpeq_epi8(_mm_max_epu8(self.0, other.0), self.0) })
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_and_si128(self.0, other.0) })
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe {
            _mm_or_si128(
                _mm_and_si128(self.0, first.0),
                _mm_andnot_si128(self.0, second.0),
            )
        })
    }
}

/// 8 bytes that are operated on at once.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[derive(Copy, Clone)]
pub struct Bytes8([u8; 8]);

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
impl Bytes8 {
    #[inline(always)]
    pub fn new(bytes: [u8; 8]) -> Self {
        Self(bytes)
    }

    #[inline(always)]
    pub fn to_array(self) -> [u8; 8] {
        self.0
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        self.zip(other, u8::wrapping_add)
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        self.zip(other, |a, b| (a & b) + ((a ^ b) >> 1))
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        self.zip(other, |a, b| if a >= b { 255 } else { 0 })
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        self.zip(other, |a, b| a & b)
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        let first = self.zip(first, |mask, value| mask & value);
        let second = self.zip(second, |mask, value| !mask & value);
        first.zip(second, |a, b| a | b)
    }

    #[inline(always)]
    fn zip(self, other: Self, f: impl Fn(u8, u8) -> u8) -> Self {
        Self(std::array::from_fn(|i| f(self.0[i], other.0[i])))
    }
}

/// 16 bytes that are operated on at once.
#[cfg(target_arch = "aarch64")]
#[derive(Copy, Clone)]
pub struct Bytes16(uint8x16_t);

#[cfg(target_arch = "aarch64")]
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

/// The sum of many bytes, which is only large enough for 128 times 16 of them.
#[cfg(target_arch = "aarch64")]
#[derive(Copy, Clone)]
pub struct Sum(uint16x8_t);

#[cfg(target_arch = "aarch64")]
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

/// 16 bytes that are operated on at once.
#[cfg(target_arch = "x86_64")]
#[derive(Copy, Clone)]
pub struct Bytes16(__m128i);

#[cfg(target_arch = "x86_64")]
#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes16 {
    #[inline(always)]
    pub fn new(bytes: &[u8; 16]) -> Self {
        // SAFETY: SSE2 is always available, and there are 16 bytes to read
        Self(unsafe { _mm_loadu_si128(bytes.as_ptr().cast()) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_sub_epi8(self.0, other.0) })
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        Self(Bytes8(self.0).average(Bytes8(other.0)).0)
    }

    #[inline(always)]
    pub fn abs_diff(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe {
            _mm_or_si128(
                _mm_subs_epu8(self.0, other.0),
                _mm_subs_epu8(other.0, self.0),
            )
        })
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        Self(Bytes8(self.0).at_least(Bytes8(other.0)).0)
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        Self(Bytes8(self.0).select(Bytes8(first.0), Bytes8(second.0)).0)
    }

    /// Returns how far away each byte is from 0, where values above 127 are negative.
    #[inline(always)]
    pub fn magnitude(self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_min_epu8(self.0, _mm_sub_epi8(_mm_setzero_si128(), self.0)) })
    }
}

/// The sum of many bytes, which is only large enough for 128 times 16 of them.
#[cfg(target_arch = "x86_64")]
#[derive(Copy, Clone)]
pub struct Sum(__m128i);

#[cfg(target_arch = "x86_64")]
#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Sum {
    #[inline(always)]
    pub fn new() -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_setzero_si128() })
    }

    /// Adds all of the bytes. This can be called 128 times before it could overflow.
    #[inline(always)]
    pub fn add(self, bytes: Bytes16) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_add_epi64(self.0, _mm_sad_epu8(bytes.0, _mm_setzero_si128())) })
    }

    #[inline(always)]
    pub fn total(self) -> u32 {
        // SAFETY: SSE2 is always available
        unsafe {
            let upper = _mm_unpackhi_epi64(self.0, self.0);
            _mm_cvtsi128_si32(_mm_add_epi64(self.0, upper)) as u32
        }
    }
}

/// 16 bytes that are operated on at once.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[derive(Copy, Clone)]
pub struct Bytes16([u8; 16]);

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
impl Bytes16 {
    #[inline(always)]
    pub fn new(bytes: &[u8; 16]) -> Self {
        Self(*bytes)
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        self.zip(other, u8::wrapping_sub)
    }

    /// The average of each byte, rounded down.
    #[inline(always)]
    pub fn average(self, other: Self) -> Self {
        self.zip(other, |a, b| (a & b) + ((a ^ b) >> 1))
    }

    #[inline(always)]
    pub fn abs_diff(self, other: Self) -> Self {
        self.zip(other, u8::abs_diff)
    }

    /// Returns bytes with all bits set wherever this is at least as large as the other one.
    #[inline(always)]
    pub fn at_least(self, other: Self) -> Self {
        self.zip(other, |a, b| if a >= b { 255 } else { 0 })
    }

    /// Chooses bits from the first one where they are set in here, and from the second one otherwise.
    #[inline(always)]
    pub fn select(self, first: Self, second: Self) -> Self {
        let first = self.zip(first, |mask, value| mask & value);
        let second = self.zip(second, |mask, value| !mask & value);
        first.zip(second, |a, b| a | b)
    }

    /// Returns how far away each byte is from 0, where values above 127 are negative.
    #[inline(always)]
    pub fn magnitude(self) -> Self {
        Self(self.0.map(|value| (value as i8).unsigned_abs()))
    }

    #[inline(always)]
    fn zip(self, other: Self, f: impl Fn(u8, u8) -> u8) -> Self {
        Self(std::array::from_fn(|i| f(self.0[i], other.0[i])))
    }
}

/// The sum of many bytes, which is only large enough for 128 times 16 of them.
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[derive(Copy, Clone)]
pub struct Sum(u32);

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
impl Sum {
    #[inline(always)]
    pub fn new() -> Self {
        Self(0)
    }

    /// Adds all of the bytes. This can be called 128 times before it could overflow.
    #[inline(always)]
    pub fn add(self, bytes: Bytes16) -> Self {
        Self(self.0 + bytes.0.iter().map(|&byte| byte as u32).sum::<u32>())
    }

    #[inline(always)]
    pub fn total(self) -> u32 {
        self.0
    }
}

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
}
