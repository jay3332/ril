//! Writes and reads integers that do not take up entire bytes, starting from the least significant bit.

#![allow(dead_code)] // what is used depends on the enabled features

/// Writes bits to a vector.
#[derive(Clone, Default)]
pub struct BitWriter {
    out: Vec<u8>,
    buffer: u64,
    len: u32,
}

impl BitWriter {
    pub const fn new(out: Vec<u8>) -> Self {
        Self {
            out,
            buffer: 0,
            len: 0,
        }
    }

    /// Adds bits to the buffer, which must have enough space for them. All bits above `len` have to be 0.
    #[inline(always)]
    pub fn add(&mut self, bits: u64, len: u32) {
        debug_assert!(self.len + len < 64 && bits >> len == 0);
        self.buffer |= bits << self.len;
        self.len += len;
    }

    /// Writes all whole bytes in the buffer, which leaves space for at least 56 bits.
    #[inline(always)]
    pub fn flush(&mut self) {
        if self.out.capacity() - self.out.len() < 8 {
            self.out.reserve(4096);
        }
        let bytes = self.len / 8;
        // SAFETY: there is space for at least 8 more bytes, and all of them are written to
        unsafe {
            let end = self.out.as_mut_ptr().add(self.out.len());
            end.cast::<[u8; 8]>().write(self.buffer.to_le_bytes());
            self.out.set_len(self.out.len() + bytes as usize);
        }
        // Not all 64 bits can be in use, since there are never more than 7 left over from before
        self.buffer >>= bytes * 8;
        self.len %= 8;
    }

    /// Adds up to 56 bits and writes them.
    #[inline(always)]
    pub fn write(&mut self, bits: u64, len: u32) {
        self.add(bits, len);
        self.flush();
    }

    /// Writes up to 56 bits for each value. This is faster than writing them one by one, as it only has to be
    /// checked once whether there is enough space.
    #[inline(always)]
    pub fn write_all<T>(
        &mut self,
        values: impl ExactSizeIterator<Item = T>,
        get: impl Fn(T) -> (u64, u32),
    ) {
        let count = values.len();
        self.out.reserve((count + 1) * 8);
        let (mut buffer, mut len) = (self.buffer, self.len);
        let mut position = self.out.len();
        let start = self.out.as_mut_ptr();
        // This does not trust the iterator to be right about its length
        for value in values.take(count) {
            let (bits, bit_len) = get(value);
            assert!(bit_len <= 56);
            buffer |= bits << len;
            len += bit_len;
            // SAFETY: there never are more than 7 bits left over, so this can move forward by at most 7 bytes
            // for each value, while there is space for 8 of them and another 8 at the end
            unsafe {
                let end = start.add(position).cast::<[u8; 8]>();
                end.write(buffer.to_le_bytes());
            }
            position += (len / 8) as usize;
            buffer >>= len & !7;
            len %= 8;
        }
        // SAFETY: everything before this was written to
        unsafe { self.out.set_len(position) };
        (self.buffer, self.len) = (buffer, len);
    }

    /// Fills the current byte with zeros, and returns everything that was written.
    pub fn align(&mut self) -> &mut Vec<u8> {
        self.len = self.len.next_multiple_of(8);
        self.flush();
        &mut self.out
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        self.out
    }
}

/// Reads bits from a slice.
///
/// There is no error when reading more bits than there are, as checking for that every time would be slow.
/// These are zeros instead, and [`Self::is_exhausted`] returns whether that has happened.
#[derive(Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    position: usize,
    /// Can have more bits than `len`, in which case they are the ones that come next.
    pub buffer: u64,
    /// This is negative if bits were read which do not exist.
    pub len: i32,
}

impl<'a> BitReader<'a> {
    pub const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            buffer: 0,
            len: 0,
        }
    }

    /// Whether [`Self::refill_fast`] can be called.
    #[inline(always)]
    pub const fn can_refill_fast(&self) -> bool {
        self.position + 8 <= self.data.len()
    }

    /// Fills the buffer with at least 56 bits. There must be at least 8 bytes left.
    #[inline(always)]
    pub fn refill_fast(&mut self) {
        debug_assert!(self.can_refill_fast() && self.len >= 0);
        // SAFETY: the caller made sure of this. An out of bounds position is not possible as it only ever
        // increases in here by what was read.
        let bytes = unsafe {
            self.data
                .as_ptr()
                .add(self.position)
                .cast::<[u8; 8]>()
                .read()
        };
        self.buffer |= u64::from_le_bytes(bytes) << self.len;
        // Only entire bytes are added, but there is no harm in the rest being in the buffer already
        self.position += ((63 - self.len) >> 3) as usize;
        self.len |= 56;
    }

    /// Fills the buffer with at least 56 bits, or whatever is left.
    #[inline]
    pub fn refill(&mut self) {
        if self.can_refill_fast() && self.len >= 0 {
            self.refill_fast();
            return;
        }
        if self.len < 0 {
            return;
        }
        // The upper bits could be of bytes that are about to be added again
        self.buffer &= u64::MAX.checked_shr(64 - self.len as u32).unwrap_or(0);
        while self.len < 56 && self.position < self.data.len() {
            self.buffer |= u64::from(self.data[self.position]) << self.len;
            self.position += 1;
            self.len += 8;
        }
    }

    #[inline(always)]
    pub const fn consume(&mut self, len: u32) {
        self.buffer >>= len;
        self.len -= len as i32;
    }

    /// Reads up to 32 bits, all of which have to be in the buffer.
    #[inline(always)]
    pub const fn take(&mut self, len: u32) -> u32 {
        let value = self.peek(len);
        self.consume(len);
        value
    }

    #[inline(always)]
    pub const fn peek(&self, len: u32) -> u32 {
        (self.buffer & ((1 << len) - 1)) as u32
    }

    /// Reads up to 32 bits.
    #[inline]
    pub fn read(&mut self, len: u32) -> u32 {
        if self.len < len as i32 {
            self.refill();
        }
        self.take(len)
    }

    /// Whether more bits were read than there are.
    pub const fn is_exhausted(&self) -> bool {
        self.len < 0
    }

    /// Skips to the next byte, and returns the position of it.
    pub fn align(&mut self) -> Option<usize> {
        let len = usize::try_from(self.len).ok()?;
        let position = self.position - len / 8;
        (self.position, self.buffer, self.len) = (position, 0, 0);
        Some(position)
    }

    /// Returns the bytes at a position that was returned by [`Self::align`].
    pub fn bytes(&self, position: usize, len: usize) -> Option<&'a [u8]> {
        self.data.get(position..)?.get(..len)
    }

    /// Continues reading from the given position.
    pub const fn seek(&mut self, position: usize) {
        (self.position, self.buffer, self.len) = (position, 0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_round_trip() {
        let values = (0..1000_u64)
            .map(|i| {
                let len = (i * 7 % 33) as u32;
                (
                    i.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32 & ((1 << len) - 1),
                    len,
                )
            })
            .collect::<Vec<_>>();

        let mut writer = BitWriter::default();
        for &(value, len) in &values {
            writer.write(value, len);
        }
        let bytes = writer.finish();

        let mut reader = BitReader::new(&bytes);
        for (value, len) in values {
            assert_eq!(u64::from(reader.read(len)), value);
        }
        assert!(!reader.is_exhausted());
        reader.read(8);
        assert!(reader.is_exhausted());
    }
}
