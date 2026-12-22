//! Operations using SSE2, which is always available.

#![allow(
    unused_unsafe,
    reason = "most of these are only unsafe in older versions of Rust"
)]

#[allow(clippy::wildcard_imports)]
use std::arch::x86_64::*;

#[derive(Copy, Clone)]
pub struct Bytes8(__m128i);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes8 {
    /// Uses a single pixel, where it does not matter what the other bytes are.
    #[inline(always)]
    pub fn from_pixel(pixel: [u8; 4]) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_cvtsi32_si128(i32::from_le_bytes(pixel)) })
    }

    /// Returns the first pixel.
    #[inline(always)]
    pub fn to_pixel(self) -> [u8; 4] {
        // SAFETY: SSE2 is always available
        unsafe { _mm_cvtsi128_si32(self.0) }.to_le_bytes()
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_adds_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn saturating_sub(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_subs_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_and_si128(_mm_srli_epi16::<1>(self.0), _mm_set1_epi8(127)) })
    }

    /// Returns the pixel on the left if the ones above are more similar to each other than the ones on the
    /// left are, or the one above otherwise.
    #[inline(always)]
    pub fn select_pixel(left: Self, top: Self, top_left: Self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            let mask = _mm_cvtsi32_si128(-1);
            let sum = |a, b| _mm_sad_epu8(_mm_and_si128(a, mask), _mm_and_si128(b, mask));
            let (top_sum, left_sum) = (sum(top.0, top_left.0), sum(left.0, top_left.0));
            let is_left = _mm_cmpgt_epi32(left_sum, top_sum);
            Self(is_left).select(left, top)
        }
    }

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

#[derive(Copy, Clone)]
pub struct Bytes16(__m128i);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Bytes16 {
    #[inline(always)]
    pub fn from_halves(first: [u8; 8], second: [u8; 8]) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_unpacklo_epi64(Bytes8::new(first).0, Bytes8::new(second).0) })
    }

    #[inline(always)]
    pub fn to_halves(self) -> [[u8; 8]; 2] {
        // SAFETY: both are 16 bytes that can have any value
        unsafe { std::mem::transmute(self.0) }
    }

    #[inline(always)]
    pub fn splat(value: u8) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_set1_epi8(value as i8) })
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_adds_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn max(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_max_epu8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_and_si128(self.0, other.0) })
    }

    #[inline(always)]
    pub fn not(self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_xor_si128(self.0, _mm_set1_epi8(-1)) })
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        Self(Bytes8(self.0).halve().0)
    }

    /// Subtracts 128, so that values are between -128 and 127.
    #[inline(always)]
    pub fn to_signed(self) -> Signed16 {
        // SAFETY: SSE2 is always available
        Signed16(unsafe { _mm_xor_si128(self.0, _mm_set1_epi8(-128)) })
    }

    /// Swaps the rows and columns of two blocks of 8x8 bytes, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 8]) -> [Self; 8] {
        /// Returns two rows of the result in each register.
        #[inline(always)]
        fn transpose(rows: [__m128i; 8]) -> [__m128i; 4] {
            // SAFETY: SSE2 is always available
            unsafe {
                let [a, b, c, d, e, f, g, h] = rows;
                let (ab, cd) = (_mm_unpacklo_epi8(a, b), _mm_unpacklo_epi8(c, d));
                let (ef, gh) = (_mm_unpacklo_epi8(e, f), _mm_unpacklo_epi8(g, h));
                let (low_0, high_0) = (_mm_unpacklo_epi16(ab, cd), _mm_unpackhi_epi16(ab, cd));
                let (low_1, high_1) = (_mm_unpacklo_epi16(ef, gh), _mm_unpackhi_epi16(ef, gh));
                [
                    _mm_unpacklo_epi32(low_0, low_1),
                    _mm_unpackhi_epi32(low_0, low_1),
                    _mm_unpacklo_epi32(high_0, high_1),
                    _mm_unpackhi_epi32(high_0, high_1),
                ]
            }
        }
        let rows = rows.map(|row| row.0);
        let first = transpose(rows);
        // SAFETY: SSE2 is always available
        unsafe {
            let second = transpose(rows.map(|row| _mm_unpackhi_epi64(row, row)));
            std::array::from_fn(|i| {
                let (first, second) = (first[i / 2], second[i / 2]);
                Self(if i % 2 == 0 {
                    _mm_unpacklo_epi64(first, second)
                } else {
                    _mm_unpackhi_epi64(first, second)
                })
            })
        }
    }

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

#[derive(Copy, Clone)]
pub struct Sum(__m128i);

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

/// 8 signed integers with 16 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Ints(__m128i);

impl Ints {
    #[inline(always)]
    pub fn from_halves(first: [i16; 4], second: [i16; 4]) -> Self {
        // SAFETY: SSE2 is always available, and both arrays have the size of the integer
        Self(unsafe {
            _mm_unpacklo_epi64(
                _mm_cvtsi64_si128(std::mem::transmute::<[i16; 4], i64>(first)),
                _mm_cvtsi64_si128(std::mem::transmute::<[i16; 4], i64>(second)),
            )
        })
    }

    /// Returns the sum of `self * other`.
    #[inline(always)]
    pub fn sum_of_products(self, other: Self) -> i32 {
        // SAFETY: SSE2 is always available
        unsafe {
            let sums = _mm_madd_epi16(self.0, other.0);
            let sums = _mm_add_epi32(sums, _mm_shuffle_epi32::<0b01_00_11_10>(sums));
            _mm_cvtsi128_si32(_mm_add_epi32(
                sums,
                _mm_shuffle_epi32::<0b10_11_00_01>(sums),
            ))
        }
    }

    /// Returns the sums of the first and of the last 4 values.
    #[inline(always)]
    pub fn sum_halves(self) -> [i32; 2] {
        // SAFETY: SSE2 is always available
        unsafe {
            let sums = _mm_madd_epi16(self.0, _mm_set1_epi16(1));
            let sums = _mm_add_epi32(sums, _mm_shuffle_epi32::<0b10_11_00_01>(sums));
            [
                _mm_cvtsi128_si32(sums),
                _mm_cvtsi128_si32(_mm_shuffle_epi32::<0b01_00_11_10>(sums)),
            ]
        }
    }

    /// Limits the result to what fits.
    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_adds_epi16(self.0, other.0) })
    }

    /// Returns `self * FACTOR >> 16`. The factor has to be even if it does not fit into an [`i16`].
    #[inline(always)]
    pub fn scale<const FACTOR: i32>(self) -> Self {
        const { assert!(FACTOR >= 0 && FACTOR < 1 << 16 && (FACTOR < 1 << 15 || FACTOR % 2 == 0)) }
        // SAFETY: SSE2 is always available
        unsafe {
            let result = Self(_mm_mulhi_epi16(self.0, _mm_set1_epi16(FACTOR as i16)));
            if FACTOR < 1 << 15 {
                result
            } else {
                // The factor became `FACTOR - (1 << 16)`
                result.add(self)
            }
        }
    }

    /// Swaps the rows and columns of two blocks of 4x4 integers, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 4]) -> [Self; 4] {
        // SAFETY: SSE2 is always available
        unsafe {
            let [a, b, c, d] = rows.map(|row| row.0);
            let (ab, cd) = (_mm_unpacklo_epi16(a, b), _mm_unpacklo_epi16(c, d));
            let (first_0, first_1) = (_mm_unpacklo_epi32(ab, cd), _mm_unpackhi_epi32(ab, cd));
            let (ab, cd) = (_mm_unpackhi_epi16(a, b), _mm_unpackhi_epi16(c, d));
            let (second_0, second_1) = (_mm_unpacklo_epi32(ab, cd), _mm_unpackhi_epi32(ab, cd));
            [
                Self(_mm_unpacklo_epi64(first_0, second_0)),
                Self(_mm_unpackhi_epi64(first_0, second_0)),
                Self(_mm_unpacklo_epi64(first_1, second_1)),
                Self(_mm_unpackhi_epi64(first_1, second_1)),
            ]
        }
    }

    #[inline(always)]
    pub fn new(values: &[i16; 8]) -> Self {
        // SAFETY: SSE2 is always available, and there are 8 values to read
        Self(unsafe { _mm_loadu_si128(values.as_ptr().cast()) })
    }

    #[inline(always)]
    pub fn splat(value: i16) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_set1_epi16(value) })
    }

    #[inline(always)]
    pub fn from_bytes(bytes: Bytes8) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_unpacklo_epi8(bytes.0, _mm_setzero_si128()) })
    }

    #[inline(always)]
    pub fn to_array(self) -> [i16; 8] {
        // SAFETY: both are 16 bytes that can have any value
        unsafe { std::mem::transmute(self.0) }
    }

    /// Limits every value to what fits into a byte.
    #[inline(always)]
    pub fn to_bytes(self) -> Bytes8 {
        // SAFETY: SSE2 is always available
        Bytes8(unsafe { _mm_packus_epi16(self.0, self.0) })
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_add_epi16(self.0, other.0) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_sub_epi16(self.0, other.0) })
    }

    /// Multiplies all values, and only keeps the lower half of the result.
    #[inline(always)]
    pub fn mul(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_mullo_epi16(self.0, other.0) })
    }

    /// Returns `self * factor * 2 >> 16`. The factor must be less than 2^14.
    #[inline(always)]
    pub fn mul_high(self, factor: i16) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_mulhi_epi16(self.0, _mm_set1_epi16(factor * 2)) })
    }

    #[inline(always)]
    pub fn shift_left<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_slli_epi16::<N>(self.0) })
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_srai_epi16::<N>(self.0) })
    }

    #[inline(always)]
    pub fn abs(self) -> Self {
        self.copy_sign(self)
    }

    /// Changes the sign of values wherever the other one is negative.
    #[inline(always)]
    pub fn copy_sign(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            let sign = _mm_srai_epi16::<15>(other.0);
            Self(_mm_sub_epi16(_mm_xor_si128(self.0, sign), sign))
        }
    }

    /// Multiplies everything as unsigned integers, and only keeps the upper half of the result.
    #[inline(always)]
    pub fn mul_high_unsigned(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_mulhi_epu16(self.0, other.0) })
    }

    /// Divides everything by `1 << N` and rounds to the nearest value.
    #[inline(always)]
    pub fn round_shift<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            let half = _mm_set1_epi16(1 << N >> 1);
            Self(_mm_srai_epi16::<N>(_mm_add_epi16(self.0, half)))
        }
    }

    /// Returns `self * a + other * b` without losing any precision.
    #[inline(always)]
    pub fn combine(self, a: i16, other: Self, b: i16) -> Wide {
        // SAFETY: SSE2 is always available
        unsafe {
            let factors = _mm_set1_epi32((a as u16 as u32 | (b as u16 as u32) << 16) as i32);
            Wide(
                _mm_madd_epi16(_mm_unpacklo_epi16(self.0, other.0), factors),
                _mm_madd_epi16(_mm_unpackhi_epi16(self.0, other.0), factors),
            )
        }
    }

    /// Returns `self << N` without losing any precision.
    #[inline(always)]
    pub fn widen<const N: i32>(self) -> Wide {
        // SAFETY: SSE2 is always available
        unsafe {
            // Having the value twice results in it being in the upper half, regardless of what is below
            let low = _mm_srai_epi32::<16>(_mm_unpacklo_epi16(self.0, self.0));
            let high = _mm_srai_epi32::<16>(_mm_unpackhi_epi16(self.0, self.0));
            Wide(_mm_slli_epi32::<N>(low), _mm_slli_epi32::<N>(high))
        }
    }

    /// Swaps rows and columns.
    #[inline(always)]
    pub fn transpose(rows: [Self; 8]) -> [Self; 8] {
        // SAFETY: SSE2 is always available
        unsafe {
            let [a, b, c, d, e, f, g, h] = rows.map(|row| row.0);
            let (ab_0, ab_1) = (_mm_unpacklo_epi16(a, b), _mm_unpackhi_epi16(a, b));
            let (cd_0, cd_1) = (_mm_unpacklo_epi16(c, d), _mm_unpackhi_epi16(c, d));
            let (ef_0, ef_1) = (_mm_unpacklo_epi16(e, f), _mm_unpackhi_epi16(e, f));
            let (gh_0, gh_1) = (_mm_unpacklo_epi16(g, h), _mm_unpackhi_epi16(g, h));
            let (top_0, top_1) = (
                _mm_unpacklo_epi32(ab_0, cd_0),
                _mm_unpackhi_epi32(ab_0, cd_0),
            );
            let (top_2, top_3) = (
                _mm_unpacklo_epi32(ab_1, cd_1),
                _mm_unpackhi_epi32(ab_1, cd_1),
            );
            let (low_0, low_1) = (
                _mm_unpacklo_epi32(ef_0, gh_0),
                _mm_unpackhi_epi32(ef_0, gh_0),
            );
            let (low_2, low_3) = (
                _mm_unpacklo_epi32(ef_1, gh_1),
                _mm_unpackhi_epi32(ef_1, gh_1),
            );
            [
                _mm_unpacklo_epi64(top_0, low_0),
                _mm_unpackhi_epi64(top_0, low_0),
                _mm_unpacklo_epi64(top_1, low_1),
                _mm_unpackhi_epi64(top_1, low_1),
                _mm_unpacklo_epi64(top_2, low_2),
                _mm_unpackhi_epi64(top_2, low_2),
                _mm_unpacklo_epi64(top_3, low_3),
                _mm_unpackhi_epi64(top_3, low_3),
            ]
            .map(Self)
        }
    }
}

/// 8 signed integers with 32 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Wide(__m128i, __m128i);

impl Wide {
    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            Self(
                _mm_add_epi32(self.0, other.0),
                _mm_add_epi32(self.1, other.1),
            )
        }
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            Self(
                _mm_sub_epi32(self.0, other.0),
                _mm_sub_epi32(self.1, other.1),
            )
        }
    }

    /// Divides everything by `1 << N` and rounds to the nearest value. The result is limited to 16 bits.
    #[inline(always)]
    pub fn narrow<const N: i32>(self) -> Ints {
        // SAFETY: SSE2 is always available
        unsafe {
            let half = _mm_set1_epi32(1 << (N - 1));
            Ints(_mm_packs_epi32(
                _mm_srai_epi32::<N>(_mm_add_epi32(self.0, half)),
                _mm_srai_epi32::<N>(_mm_add_epi32(self.1, half)),
            ))
        }
    }
}

/// Writes 8 pixels with 3 channels each.
#[inline(always)]
pub fn interleave(channels: [Bytes8; 3], out: &mut [u8; 24]) {
    let [a, b, c] = channels;
    // SAFETY: SSE2 is always available, and both types are 16 bytes
    let pixels: [[u8; 4]; 8] = unsafe {
        let (ab, c) = (
            _mm_unpacklo_epi8(a.0, b.0),
            _mm_unpacklo_epi8(c.0, _mm_setzero_si128()),
        );
        std::mem::transmute([_mm_unpacklo_epi16(ab, c), _mm_unpackhi_epi16(ab, c)])
    };
    // The last byte of each pixel is overwritten by the next one
    for (i, pixel) in pixels[..7].iter().enumerate() {
        out[i * 3..i * 3 + 4].copy_from_slice(pixel);
    }
    out[21..].copy_from_slice(&pixels[7][..3]);
}

/// Reads 8 pixels with 3 channels each.
#[inline(always)]
pub fn deinterleave(pixels: &[u8; 24]) -> [Bytes8; 3] {
    std::array::from_fn(|channel| Bytes8::new(std::array::from_fn(|i| pixels[i * 3 + channel])))
}

/// Reads the first 3 channels of 8 pixels with 4 channels each.
#[inline(always)]
pub fn deinterleave_4(pixels: &[u8; 32]) -> [Bytes8; 3] {
    // SAFETY: SSE2 is always available, and there are 32 bytes to read
    unsafe {
        let low = _mm_loadu_si128(pixels.as_ptr().cast());
        let high = _mm_loadu_si128(pixels.as_ptr().add(16).cast());
        let mask = _mm_set1_epi32(255);
        let pack = |low, high| {
            let words = _mm_packs_epi32(_mm_and_si128(low, mask), _mm_and_si128(high, mask));
            Bytes8(_mm_packus_epi16(words, words))
        };
        [
            pack(low, high),
            pack(_mm_srli_epi32::<8>(low), _mm_srli_epi32::<8>(high)),
            pack(_mm_srli_epi32::<16>(low), _mm_srli_epi32::<16>(high)),
        ]
    }
}

/// Returns a bit for each value that is not zero, starting from the least significant one.
#[inline(always)]
pub fn nonzero_mask(rows: &[Ints; 8]) -> u64 {
    let mut mask = 0;
    for (i, pair) in rows.chunks_exact(2).enumerate() {
        // SAFETY: SSE2 is always available
        let zeros = unsafe {
            let bytes = _mm_packs_epi16(pair[0].0, pair[1].0);
            _mm_movemask_epi8(_mm_cmpeq_epi8(bytes, _mm_setzero_si128()))
        };
        mask |= (zeros as u16 as u64) << (i * 16);
    }
    !mask
}

/// Same as [`nonzero_mask`], but for only 16 values.
#[inline(always)]
pub fn nonzero_mask_16(first: Ints, second: Ints) -> u16 {
    // SAFETY: SSE2 is always available
    unsafe {
        let bytes = _mm_packs_epi16(first.0, second.0);
        !(_mm_movemask_epi8(_mm_cmpeq_epi8(bytes, _mm_setzero_si128())) as u16)
    }
}

/// 16 bytes that can be negative. Everything is limited to what fits into them.
#[derive(Copy, Clone)]
pub struct Signed16(__m128i);

#[allow(
    unused_unsafe,
    reason = "these are only unsafe in older versions of Rust"
)]
impl Signed16 {
    #[inline(always)]
    pub fn splat(value: i8) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_set1_epi8(value) })
    }

    /// The inverse of [`Bytes16::to_signed`].
    #[inline(always)]
    pub fn to_unsigned(self) -> Bytes16 {
        // SAFETY: SSE2 is always available
        Bytes16(unsafe { _mm_xor_si128(self.0, _mm_set1_epi8(-128)) })
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_adds_epi8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_subs_epi8(self.0, other.0) })
    }

    #[inline(always)]
    pub fn and(self, mask: Bytes16) -> Self {
        // SAFETY: SSE2 is always available
        Self(unsafe { _mm_and_si128(self.0, mask.0) })
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        // SAFETY: SSE2 is always available
        unsafe {
            // There is no instruction for this, so shift larger integers and get rid of what does not
            // belong to each byte
            let shifted = _mm_and_si128(
                _mm_srl_epi16(self.0, _mm_cvtsi32_si128(N)),
                _mm_set1_epi8((255_u8 >> N) as i8),
            );
            let sign = _mm_set1_epi8((128_u8 >> N) as i8);
            Self(_mm_sub_epi8(_mm_xor_si128(shifted, sign), sign))
        }
    }

    /// Multiplies this by 27, 18 and 9, then divides it by 128, where 0.5 is rounded down.
    #[inline(always)]
    pub fn spread(self) -> [Self; 3] {
        // SAFETY: SSE2 is always available
        unsafe {
            // The bytes are in the upper half of each integer, so this also divides them by 256
            let zero = _mm_setzero_si128();
            let nine = _mm_set1_epi16(9 << 8);
            let low = _mm_mulhi_epi16(_mm_unpacklo_epi8(zero, self.0), nine);
            let high = _mm_mulhi_epi16(_mm_unpackhi_epi8(zero, self.0), nine);
            let half = _mm_set1_epi16(63);
            let mut sums = (half, half);
            let mut out = [self; 3];
            for out in out.iter_mut().rev() {
                sums = (_mm_add_epi16(sums.0, low), _mm_add_epi16(sums.1, high));
                *out = Self(_mm_packs_epi16(
                    _mm_srai_epi16::<7>(sums.0),
                    _mm_srai_epi16::<7>(sums.1),
                ));
            }
            out
        }
    }
}
