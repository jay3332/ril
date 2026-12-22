//! Reads the bits of a scan, and the codes in there.

use crate::codec::DecodeResult;

const LOOKUP_BITS: u32 = 10;
const LOOKUP_SIZE: usize = 1 << LOOKUP_BITS;

/// Reads bits starting from the most significant one, up until the next marker.
///
/// There is no error when reading more than there is, as checking for that every time would be slow. These bits
/// are zeros instead, and [`Self::is_exhausted`] returns whether that has happened.
///
/// Functions that are not inlined take this by value, as it would have to be stored in memory instead of
/// registers otherwise.
#[derive(Copy, Clone)]
pub struct ScanReader<'a> {
    data: &'a [u8],
    pub position: usize,
    /// The next bits, starting from the top. There can be more than `len`.
    buffer: u64,
    len: u32,
    /// How many of the last bits do not exist.
    padding: u32,
}

impl<'a> ScanReader<'a> {
    pub const fn new(data: &'a [u8], position: usize) -> Self {
        Self {
            data,
            position,
            buffer: 0,
            len: 0,
            padding: 0,
        }
    }

    /// Makes sure that there are at least 32 bits.
    #[inline(always)]
    pub fn refill(&mut self) {
        if self.len < 32 {
            self.refill_always();
        }
    }

    /// Makes sure that there are at least 56 bits.
    ///
    /// This is faster than [`Self::refill`] if it cannot be predicted whether that would do anything.
    #[inline(always)]
    pub fn refill_always(&mut self) {
        if let Some(bytes) = self.data.get(self.position..self.position + 8) {
            let word = u64::from_be_bytes(bytes.try_into().unwrap());
            // Whether any byte is 0xFF, which has a special meaning
            let has_marker =
                (!word).wrapping_sub(0x0101_0101_0101_0101) & word & 0x8080_8080_8080_8080;
            if has_marker == 0 {
                self.buffer |= word >> self.len;
                self.position += ((63 - self.len) >> 3) as usize;
                self.len |= 56;
                return;
            }
        }
        *self = self.refill_slow();
    }

    #[cold]
    #[inline(never)]
    fn refill_slow(mut self) -> Self {
        // The other bits are about to be added again
        self.buffer &= !u64::MAX.checked_shr(self.len).unwrap_or(0);
        while self.len <= 56 {
            let byte = match self.data.get(self.position..) {
                Some([0xFF, 0x00, ..]) => {
                    self.position += 2;
                    0xFF
                }
                // Markers can be preceded by any amount of these
                Some([0xFF, 0xFF, ..]) => {
                    self.position += 1;
                    continue;
                }
                Some([0xFF, ..] | []) | None => {
                    self.padding += 8;
                    0
                }
                Some([byte, ..]) => {
                    self.position += 1;
                    *byte
                }
            };
            self.buffer |= (byte as u64) << (56 - self.len);
            self.len += 8;
        }
        // Only the bits that were not read yet are of interest
        self.padding = self.padding.min(1 << 16);
        self
    }

    #[inline(always)]
    pub const fn peek(&self, len: u32) -> u32 {
        (self.buffer >> 32 >> (32 - len)) as u32
    }

    #[inline(always)]
    pub const fn consume(&mut self, len: u32) {
        self.buffer <<= len;
        self.len -= len;
    }

    /// Reads up to 16 bits. [`Self::refill`] has to be called before.
    #[inline(always)]
    pub const fn take(&mut self, len: u32) -> u32 {
        let value = self.peek(len);
        self.consume(len);
        value
    }

    #[inline(always)]
    pub fn read(&mut self, len: u32) -> u32 {
        self.refill();
        self.take(len)
    }

    /// Reads a signed value with the given amount of bits.
    #[inline(always)]
    pub const fn take_signed(&mut self, len: u32) -> i32 {
        extend(self.take(len), len)
    }

    /// Whether more bits were read than there are.
    pub const fn is_exhausted(&self) -> bool {
        self.padding > self.len
    }

    /// Skips to what comes after the next marker, which has to be one for restarting.
    #[cold]
    #[inline(never)]
    pub fn restart(self) -> DecodeResult<Self> {
        let mut position = self.position;
        while let Some([a, b, ..]) = self.data.get(position..) {
            if *a == 0xFF && (0xD0..=0xD7).contains(b) {
                return Ok(Self::new(self.data, position + 2));
            }
            if *a == 0xFF && !matches!(b, 0x00 | 0xFF) {
                break;
            }
            position += 1;
        }
        Err("missing restart marker")
    }
}

/// Values with a 0 as their first bit are negative.
#[inline(always)]
const fn extend(value: u32, len: u32) -> i32 {
    let value = value as i32;
    if len > 0 && value < 1 << (len - 1) {
        value - (1 << len) + 1
    } else {
        value
    }
}

pub struct HuffmanTable {
    /// The symbol and code length of the next bits, or 0 if the code is longer.
    symbols: [u16; LOOKUP_SIZE],
    /// Same as `symbols` but also includes the value that follows the code, or 0 if there are not enough bits.
    /// See [`Coefficient`].
    values: [u32; LOOKUP_SIZE],
    /// The first code that is too large for each length, extended to 16 bits.
    limits: [u32; 17],
    /// What to add to a code of each length for it to become an index into `sorted`.
    offsets: [i32; 17],
    sorted: Vec<u8>,
}

/// A value, along with how many positions it is ahead and the amount of bits that it takes up.
#[derive(Copy, Clone)]
pub struct Coefficient(u32);

impl Coefficient {
    const fn new(value: i32, advance: u32, len: u32) -> Self {
        Self((value as u32) << 16 | advance << 8 | len)
    }

    #[inline(always)]
    pub const fn value(self) -> i16 {
        (self.0 >> 16) as i16
    }

    #[inline(always)]
    pub const fn advance(self) -> usize {
        (self.0 >> 8 & 127) as usize
    }

    #[inline(always)]
    pub const fn len(self) -> u32 {
        self.0 & 63
    }

    #[inline(always)]
    pub const fn exists(self) -> bool {
        self.0 != 0
    }
}

impl HuffmanTable {
    /// Creates a table from how many codes there are of each length, and their symbols.
    pub fn new(counts: &[u8; 16], sorted: &[u8], is_dc: bool) -> DecodeResult<Self> {
        let mut table = Self {
            symbols: [0; LOOKUP_SIZE],
            values: [0; LOOKUP_SIZE],
            limits: [0; 17],
            offsets: [0; 17],
            sorted: sorted.to_vec(),
        };

        let (mut code, mut index) = (0_u32, 0);
        for length in 1..=16 {
            let count = counts[length as usize - 1] as u32;
            table.offsets[length as usize] = index as i32 - code as i32;
            if code + count > 1 << length {
                return Err("invalid Huffman table");
            }
            for _ in 0..count {
                if length <= LOOKUP_BITS {
                    let start = (code << (LOOKUP_BITS - length)) as usize;
                    let len = 1 << (LOOKUP_BITS - length);
                    table.symbols[start..start + len]
                        .fill(sorted[index] as u16 | (length as u16) << 8);
                }
                code += 1;
                index += 1;
            }
            table.limits[length as usize] = code << (16 - length);
            code <<= 1;
        }

        for bits in 0..LOOKUP_SIZE as u32 {
            let entry = table.symbols[bits as usize];
            let (symbol, length) = ((entry & 255) as u32, (entry >> 8) as u32);
            if length == 0 {
                continue;
            }
            let (run, size) = if is_dc {
                (0, symbol)
            } else {
                (symbol >> 4, symbol & 15)
            };
            let total = length + size;
            table.values[bits as usize] = match (run, size) {
                // This is the end of the block
                (0, 0) if !is_dc => Coefficient::new(0, 64, length).0,
                (15, 0) => Coefficient::new(0, 16, length).0,
                // These are only possible in progressive images
                (1.., 0) => 0,
                _ if total > LOOKUP_BITS => 0,
                _ => {
                    let value = bits >> (LOOKUP_BITS - total) & ((1 << size) - 1);
                    Coefficient::new(extend(value, size), run + 1, total).0
                }
            };
        }
        Ok(table)
    }

    /// Looks up the next coefficient without consuming it, which might not exist.
    #[inline(always)]
    pub const fn coefficient(&self, reader: &ScanReader<'_>) -> Coefficient {
        Coefficient(self.values[reader.peek(LOOKUP_BITS) as usize])
    }

    /// Reads a symbol, for which at least 16 bits are needed.
    #[inline(always)]
    pub fn symbol(&self, reader: &mut ScanReader<'_>) -> DecodeResult<u32> {
        let entry = self.symbols[reader.peek(LOOKUP_BITS) as usize];
        if entry != 0 {
            reader.consume((entry >> 8) as u32);
            return Ok((entry & 255) as u32);
        }

        let bits = reader.peek(16);
        for length in LOOKUP_BITS + 1..=16 {
            if bits < self.limits[length as usize] {
                let index = (bits >> (16 - length)) as i32 + self.offsets[length as usize];
                reader.consume(length);
                return Ok(self.sorted[index as usize] as u32);
            }
        }
        Err("invalid Huffman code")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_table() {
        // Lengths 2, 2, 3, 12, 16
        let mut counts = [0; 16];
        (counts[1], counts[2], counts[11], counts[15]) = (2, 1, 1, 1);
        let table = HuffmanTable::new(&counts, &[0x01, 0x12, 0x00, 0x34, 0x56], false).unwrap();

        // 00 1, 01 01, 100, 1010_0000_0000, 1010_0000_0001_0000
        let bits = [
            0b0010_1011,
            0b0010_1000,
            0b0000_0010,
            0b1000_0000,
            0b0100_0000,
            0,
        ];
        let mut reader = ScanReader::new(&bits, 0);
        reader.refill();
        let first = table.coefficient(&reader);
        assert_eq!((first.value(), first.advance(), first.len()), (1, 1, 3));
        reader.consume(first.len());
        let second = table.coefficient(&reader);
        assert_eq!((second.value(), second.advance(), second.len()), (-2, 2, 4));
        reader.consume(second.len());
        let end = table.coefficient(&reader);
        assert!(end.exists() && end.advance() == 64);
        reader.consume(end.len());
        reader.refill();
        assert_eq!(table.symbol(&mut reader), Ok(0x34));
        reader.refill();
        assert_eq!(table.symbol(&mut reader), Ok(0x56));
    }

    #[test]
    fn test_markers() {
        let mut data = vec![0x12, 0xFF, 0x00, 0x34];
        data.extend([0x56; 20]);
        data.extend([0xFF, 0xD0, 0x78]);
        let mut reader = ScanReader::new(&data, 0);
        for expected in [0x12, 0xFF, 0x34].into_iter().chain([0x56; 20]) {
            assert_eq!(reader.read(8), expected);
        }
        assert!(!reader.is_exhausted());
        reader.read(1);
        assert!(reader.is_exhausted());
        reader = reader.restart().unwrap();
        assert_eq!(reader.read(8), 0x78);
        assert!(reader.restart().is_err());
    }
}
