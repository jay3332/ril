//! Operations for architectures without anything more specific.

#[derive(Copy, Clone)]
pub struct Bytes8([u8; 8]);

impl Bytes8 {
    /// Uses a single pixel, where it does not matter what the other bytes are.
    #[inline(always)]
    pub fn from_pixel([r, g, b, a]: [u8; 4]) -> Self {
        Self([r, g, b, a, 0, 0, 0, 0])
    }

    /// Returns the first pixel.
    #[inline(always)]
    pub fn to_pixel(self) -> [u8; 4] {
        [self.0[0], self.0[1], self.0[2], self.0[3]]
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        self.zip(other, u8::saturating_add)
    }

    #[inline(always)]
    pub fn saturating_sub(self, other: Self) -> Self {
        self.zip(other, u8::saturating_sub)
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        Self(self.0.map(|value| value >> 1))
    }

    /// Returns the pixel on the left if the ones above are more similar to each other than the ones on the
    /// left are, or the one above otherwise.
    #[inline(always)]
    pub fn select_pixel(left: Self, top: Self, top_left: Self) -> Self {
        let sum = |a: Self, b: Self| (0..4).map(|i| a.0[i].abs_diff(b.0[i]) as u32).sum::<u32>();
        if sum(top, top_left) < sum(left, top_left) {
            left
        } else {
            top
        }
    }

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

#[derive(Copy, Clone)]
pub struct Bytes16([u8; 16]);

impl Bytes16 {
    #[inline(always)]
    pub fn from_halves(first: [u8; 8], second: [u8; 8]) -> Self {
        Self(std::array::from_fn(|i| {
            if i < 8 {
                first[i]
            } else {
                second[i - 8]
            }
        }))
    }

    #[inline(always)]
    pub fn to_halves(self) -> [[u8; 8]; 2] {
        std::array::from_fn(|half| std::array::from_fn(|i| self.0[half * 8 + i]))
    }

    #[inline(always)]
    pub fn splat(value: u8) -> Self {
        Self([value; 16])
    }

    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        self.zip(other, u8::saturating_add)
    }

    #[inline(always)]
    pub fn max(self, other: Self) -> Self {
        self.zip(other, u8::max)
    }

    #[inline(always)]
    pub fn and(self, other: Self) -> Self {
        self.zip(other, |a, b| a & b)
    }

    #[inline(always)]
    pub fn not(self) -> Self {
        Self(self.0.map(|value| !value))
    }

    #[inline(always)]
    pub fn halve(self) -> Self {
        Self(self.0.map(|value| value >> 1))
    }

    /// Subtracts 128, so that values are between -128 and 127.
    #[inline(always)]
    pub fn to_signed(self) -> Signed16 {
        Signed16(self.0.map(|value| (value ^ 128) as i8))
    }

    /// Swaps the rows and columns of two blocks of 8x8 bytes, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 8]) -> [Self; 8] {
        std::array::from_fn(|y| Self(std::array::from_fn(|x| rows[x % 8].0[x / 8 * 8 + y])))
    }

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

#[derive(Copy, Clone)]
pub struct Sum(u32);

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

/// 8 signed integers with 16 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Ints([i16; 8]);

impl Ints {
    #[inline(always)]
    pub fn from_halves(first: [i16; 4], second: [i16; 4]) -> Self {
        Self(std::array::from_fn(|i| {
            if i < 4 {
                first[i]
            } else {
                second[i - 4]
            }
        }))
    }

    /// Returns the sum of `self * other`.
    #[inline(always)]
    pub fn sum_of_products(self, other: Self) -> i32 {
        let products = self.0.iter().zip(other.0);
        products.map(|(&a, b)| a as i32 * b as i32).sum()
    }

    /// Returns the sums of the first and of the last 4 values.
    #[inline(always)]
    pub fn sum_halves(self) -> [i32; 2] {
        let sum = |half: &[i16]| half.iter().map(|&value| value as i32).sum();
        [sum(&self.0[..4]), sum(&self.0[4..])]
    }

    /// Limits the result to what fits.
    #[inline(always)]
    pub fn saturating_add(self, other: Self) -> Self {
        self.zip(other, i16::saturating_add)
    }

    /// Returns `self * FACTOR >> 16`. The factor has to be even if it does not fit into an [`i16`].
    #[inline(always)]
    pub fn scale<const FACTOR: i32>(self) -> Self {
        const { assert!(FACTOR >= 0 && FACTOR < 1 << 16 && (FACTOR < 1 << 15 || FACTOR % 2 == 0)) }
        Self(self.0.map(|value| (value as i32 * FACTOR >> 16) as i16))
    }

    /// Swaps the rows and columns of two blocks of 4x4 integers, which are in the first and second half of
    /// each row.
    #[inline(always)]
    pub fn transpose_halves(rows: [Self; 4]) -> [Self; 4] {
        std::array::from_fn(|y| Self(std::array::from_fn(|x| rows[x % 4].0[x / 4 * 4 + y])))
    }

    #[inline(always)]
    pub fn new(values: &[i16; 8]) -> Self {
        Self(*values)
    }

    #[inline(always)]
    pub fn splat(value: i16) -> Self {
        Self([value; 8])
    }

    #[inline(always)]
    pub fn from_bytes(bytes: Bytes8) -> Self {
        Self(bytes.0.map(i16::from))
    }

    #[inline(always)]
    pub fn to_array(self) -> [i16; 8] {
        self.0
    }

    /// Limits every value to what fits into a byte.
    #[inline(always)]
    pub fn to_bytes(self) -> Bytes8 {
        Bytes8(self.0.map(|value| value.clamp(0, 255) as u8))
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        self.zip(other, i16::wrapping_add)
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        self.zip(other, i16::wrapping_sub)
    }

    /// Multiplies all values, and only keeps the lower half of the result.
    #[inline(always)]
    pub fn mul(self, other: Self) -> Self {
        self.zip(other, i16::wrapping_mul)
    }

    /// Returns `self * factor * 2 >> 16`. The factor must be less than 2^14.
    #[inline(always)]
    pub fn mul_high(self, factor: i16) -> Self {
        Self(
            self.0
                .map(|value| (value as i32 * factor as i32 * 2 >> 16) as i16),
        )
    }

    #[inline(always)]
    pub fn shift_left<const N: i32>(self) -> Self {
        Self(self.0.map(|value| value << N))
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        Self(self.0.map(|value| value >> N))
    }

    #[inline(always)]
    pub fn abs(self) -> Self {
        self.copy_sign(self)
    }

    /// Changes the sign of values wherever the other one is negative.
    #[inline(always)]
    pub fn copy_sign(self, other: Self) -> Self {
        self.zip(other, |value, other| {
            if other < 0 {
                value.wrapping_neg()
            } else {
                value
            }
        })
    }

    /// Multiplies everything as unsigned integers, and only keeps the upper half of the result.
    #[inline(always)]
    pub fn mul_high_unsigned(self, other: Self) -> Self {
        self.zip(other, |a, b| {
            (a as u16 as u32 * b as u16 as u32 >> 16) as i16
        })
    }

    /// Divides everything by `1 << N` and rounds to the nearest value.
    #[inline(always)]
    pub fn round_shift<const N: i32>(self) -> Self {
        Self(self.0.map(|value| value.wrapping_add(1 << N >> 1) >> N))
    }

    /// Returns `self * a + other * b` without losing any precision.
    #[inline(always)]
    pub fn combine(self, a: i16, other: Self, b: i16) -> Wide {
        Wide(std::array::from_fn(|i| {
            self.0[i] as i32 * a as i32 + other.0[i] as i32 * b as i32
        }))
    }

    /// Returns `self << N` without losing any precision.
    #[inline(always)]
    pub fn widen<const N: i32>(self) -> Wide {
        Wide(self.0.map(|value| (value as i32) << N))
    }

    /// Swaps rows and columns.
    #[inline(always)]
    pub fn transpose(rows: [Self; 8]) -> [Self; 8] {
        std::array::from_fn(|y| Self(std::array::from_fn(|x| rows[x].0[y])))
    }

    #[inline(always)]
    fn zip(self, other: Self, f: impl Fn(i16, i16) -> i16) -> Self {
        Self(std::array::from_fn(|i| f(self.0[i], other.0[i])))
    }
}

/// 8 signed integers with 32 bits that are operated on at once.
#[derive(Copy, Clone)]
pub struct Wide([i32; 8]);

impl Wide {
    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i].wrapping_add(other.0[i])))
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i].wrapping_sub(other.0[i])))
    }

    /// Divides everything by `1 << N` and rounds to the nearest value. The result is limited to 16 bits.
    #[inline(always)]
    pub fn narrow<const N: i32>(self) -> Ints {
        let half = 1 << (N - 1);
        Ints(self.0.map(|value| {
            (value.wrapping_add(half) >> N).clamp(i16::MIN as i32, i16::MAX as i32) as i16
        }))
    }
}

/// Writes 8 pixels with 3 channels each.
#[inline(always)]
pub fn interleave(channels: [Bytes8; 3], out: &mut [u8; 24]) {
    for (i, pixel) in out.chunks_exact_mut(3).enumerate() {
        for (value, channel) in pixel.iter_mut().zip(channels) {
            *value = channel.0[i];
        }
    }
}

/// Reads 8 pixels with 3 channels each.
#[inline(always)]
pub fn deinterleave(pixels: &[u8; 24]) -> [Bytes8; 3] {
    std::array::from_fn(|channel| Bytes8(std::array::from_fn(|i| pixels[i * 3 + channel])))
}

/// Reads the first 3 channels of 8 pixels with 4 channels each.
#[inline(always)]
pub fn deinterleave_4(pixels: &[u8; 32]) -> [Bytes8; 3] {
    std::array::from_fn(|channel| Bytes8(std::array::from_fn(|i| pixels[i * 4 + channel])))
}

/// Returns a bit for each value that is not zero, starting from the least significant one.
#[inline(always)]
pub fn nonzero_mask(rows: &[Ints; 8]) -> u64 {
    let values = rows.iter().flat_map(|row| row.0);
    values
        .enumerate()
        .fold(0, |mask, (i, value)| mask | u64::from(value != 0) << i)
}

/// Same as [`nonzero_mask`], but for only 16 values.
#[inline(always)]
pub fn nonzero_mask_16(first: Ints, second: Ints) -> u16 {
    let values = first.0.into_iter().chain(second.0);
    values
        .enumerate()
        .fold(0, |mask, (i, value)| mask | u16::from(value != 0) << i)
}

/// 16 bytes that can be negative. Everything is limited to what fits into them.
#[derive(Copy, Clone)]
pub struct Signed16([i8; 16]);

impl Signed16 {
    #[inline(always)]
    pub fn splat(value: i8) -> Self {
        Self([value; 16])
    }

    /// The inverse of [`Bytes16::to_signed`].
    #[inline(always)]
    pub fn to_unsigned(self) -> Bytes16 {
        Bytes16(self.0.map(|value| value as u8 ^ 128))
    }

    #[inline(always)]
    pub fn add(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| {
            self.0[i].saturating_add(other.0[i])
        }))
    }

    #[inline(always)]
    pub fn sub(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| {
            self.0[i].saturating_sub(other.0[i])
        }))
    }

    #[inline(always)]
    pub fn and(self, mask: Bytes16) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & mask.0[i] as i8))
    }

    #[inline(always)]
    pub fn shift_right<const N: i32>(self) -> Self {
        Self(self.0.map(|value| value >> N))
    }

    /// Multiplies this by 27, 18 and 9, then divides it by 128, where 0.5 is rounded down.
    #[inline(always)]
    pub fn spread(self) -> [Self; 3] {
        [27, 18, 9].map(|factor| {
            Self(
                self.0
                    .map(|value| ((value as i32 * factor + 63) >> 7) as i8),
            )
        })
    }
}
