//! Operations for architectures without anything more specific.

#[derive(Copy, Clone)]
pub struct Bytes8([u8; 8]);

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

#[derive(Copy, Clone)]
pub struct Bytes16([u8; 16]);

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
