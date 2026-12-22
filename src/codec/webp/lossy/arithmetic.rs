//! Reads bits that have different probabilities.

#[derive(Copy, Clone)]
pub struct BoolReader<'a> {
    data: &'a [u8],
    position: usize,
    /// The next bits, starting from the most significant one.
    value: u64,
    /// This always is between 128 and 255 when a bit is read.
    range: u32,
    /// How many bits there are, excluding the 8 that are currently needed.
    len: i32,
}

impl<'a> BoolReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        let mut reader = Self {
            data,
            position: 0,
            value: 0,
            range: 255,
            len: -8,
        };
        reader.refill();
        reader
    }

    #[inline(always)]
    fn refill(&mut self) {
        if let Some(bytes) = self.data.get(self.position..).and_then(<[u8]>::first_chunk) {
            // There are at most 8 bits left, so 48 more always fit
            let bits = u64::from_be_bytes(*bytes) >> 16;
            self.value |= bits << (8 - self.len);
            self.position += 6;
            self.len += 48;
        } else {
            self.refill_slow();
        }
    }

    #[cold]
    fn refill_slow(&mut self) {
        // Everything after the end is zero
        let byte = self.data.get(self.position).copied().unwrap_or(0);
        self.value |= (byte as u64) << (48 - self.len);
        self.position += 1;
        self.len += 8;
    }

    /// Reads a bit that is a zero with a probability of `probability / 256`.
    #[inline(always)]
    pub fn read(&mut self, probability: u8) -> bool {
        if self.len < 0 {
            self.refill();
        }
        let split = 1 + (((self.range - 1) * probability as u32) >> 8);
        let large_split = (split as u64) << 56;
        let bit = self.value >= large_split;
        if bit {
            self.range -= split;
            self.value -= large_split;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.value <<= shift;
        self.len -= shift as i32;
        bit
    }

    /// Makes a value negative if the next bit is set, where both are as likely.
    #[inline(always)]
    pub fn read_sign(&mut self, value: i32) -> i32 {
        if self.len < 0 {
            self.refill();
        }
        let split = (self.range + 1) >> 1;
        let large_split = (split as u64) << 56;
        // This cannot be predicted, so there should not be a branch for it
        let mask = -((self.value >= large_split) as i32);
        self.value -= large_split & mask as i64 as u64;
        self.range = if mask == 0 { split } else { self.range - split };
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.value <<= shift;
        self.len -= shift as i32;
        (value ^ mask) - mask
    }

    pub fn read_flag(&mut self) -> bool {
        self.read(128)
    }

    /// Reads an integer, starting from the most significant bit.
    pub fn read_int(&mut self, bits: u32) -> i32 {
        (0..bits).fold(0, |value, _| value << 1 | self.read_flag() as i32)
    }

    /// Reads an integer that is followed by its sign.
    pub fn read_signed(&mut self, bits: u32) -> i32 {
        let value = self.read_int(bits);
        if self.read_flag() {
            -value
        } else {
            value
        }
    }

    /// Same as [`Self::read_signed`], but the value is zero if there is no flag for it.
    pub fn read_optional(&mut self, bits: u32) -> i32 {
        if self.read_flag() {
            self.read_signed(bits)
        } else {
            0
        }
    }

    /// Whether more was read than there is.
    pub const fn is_exhausted(&self) -> bool {
        // The last bits usually are left out if they are zero, so there has to be some tolerance
        self.position > self.data.len() + 8
    }
}
