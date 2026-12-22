//! Decompresses zlib streams.

use super::{
    bits::BitReader,
    huffman::{for_each_code, is_complete},
    DecodeResult,
};

/// How many extra bytes are available after the end of the output, so that matches can be copied in chunks.
const SLACK: usize = 32;
const MAX_MATCH: usize = 258;

/// The most bits that symbols other than the ones in the subtables can have.
const LITERAL_BITS: u32 = 12;
const DISTANCE_BITS: u32 = 9;

pub const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order in which the lengths of the codes for other lengths are stored.
pub const CODE_LENGTH_ORDER: [u8; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// What a sequence of bits stands for.
///
/// The lowest 6 bits are the length of the code, which means that they can be used to shift by without any
/// masking. The next 2 bits are the amount of literals, which are stored in the upper 3 bytes. If there are
/// none, the 2 bits after it are one of the kinds below.
#[derive(Copy, Clone, Default)]
struct Entry(u32);

impl Entry {
    const INVALID: u32 = 0;
    /// The upper 16 bits are the smallest value, and the 4 bits after the kind are the amount of bits to add.
    const VALUE: u32 = 1;
    /// The upper 16 bits are the start of the subtable, and the 4 bits after the kind are its amount of bits.
    const SUBTABLE: u32 = 2;
    const END: u32 = 3;

    const fn new(kind: u32, code_length: u32, extra: u32, value: u32) -> Self {
        Self(code_length | kind << 8 | extra << 10 | value << 16)
    }

    const fn literal(value: u32, code_length: u32) -> Self {
        Self(code_length | 1 << 6 | value << 8)
    }

    #[inline(always)]
    const fn code_length(self) -> u32 {
        self.0 & 63
    }

    #[inline(always)]
    const fn literal_count(self) -> usize {
        (self.0 >> 6 & 3) as usize
    }

    #[inline(always)]
    const fn literals(self) -> u32 {
        self.0 >> 8
    }

    #[inline(always)]
    const fn kind(self) -> u32 {
        self.0 >> 8 & 3
    }

    #[inline(always)]
    const fn extra(self) -> u32 {
        self.0 >> 10 & 15
    }

    #[inline(always)]
    const fn value(self) -> usize {
        (self.0 >> 16) as usize
    }
}

/// Looks up symbols by their code. Codes that are longer than `BITS` need a second lookup.
struct Table<const SIZE: usize> {
    entries: Vec<Entry>,
}

impl<const SIZE: usize> Table<SIZE> {
    const BITS: u32 = SIZE.trailing_zeros();

    const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn build(
        &mut self,
        lengths: &[u8],
        symbol_entry: impl Fn(usize, u32) -> Entry,
    ) -> DecodeResult<()> {
        // Distances are allowed to have a single code, or none if there are only literals
        let used = lengths.iter().filter(|&&length| length > 0).count();
        match is_complete(lengths) {
            None => return Err("invalid Huffman code"),
            Some(false) if used > 1 => return Err("incomplete Huffman code"),
            _ => (),
        }

        self.entries.clear();
        self.entries.resize(SIZE, Entry::default());

        let longest = lengths.iter().copied().max().unwrap_or(0) as u32;
        let subtable_bits = longest.saturating_sub(Self::BITS);
        for_each_code(lengths, |symbol, length, code| {
            if length <= Self::BITS {
                let entry = symbol_entry(symbol, length);
                for slot in self.entries[code as usize..SIZE]
                    .iter_mut()
                    .step_by(1 << length)
                {
                    *slot = entry;
                }
                return;
            }

            let prefix = code as usize & (SIZE - 1);
            if self.entries[prefix].kind() != Entry::SUBTABLE {
                let start = self.entries.len();
                self.entries[prefix] =
                    Entry::new(Entry::SUBTABLE, Self::BITS, subtable_bits, start as u32);
                self.entries
                    .resize(start + (1 << subtable_bits), Entry::default());
            }
            let start = self.entries[prefix].value();
            let (code, length) = (code as usize >> Self::BITS, length - Self::BITS);
            let entry = symbol_entry(symbol, length);
            let subtable = &mut self.entries[start..start + (1 << subtable_bits)];
            for slot in subtable[code..].iter_mut().step_by(1 << length) {
                *slot = entry;
            }
        });
        Ok(())
    }

    /// Combines multiple literals that fit into a single lookup.
    fn combine_literals(&mut self) {
        let table: &mut [Entry; SIZE] = (&mut self.entries[..SIZE]).try_into().unwrap();
        // The entries that are combined with are always at smaller indices, or are the same one. Going
        // backwards means that those are still unchanged.
        for index in (0..SIZE).rev() {
            let first = table[index];
            if first.literal_count() == 0 {
                continue;
            }
            let length = first.code_length();
            let second = table[index >> length];
            let total = length + second.code_length();
            if second.literal_count() == 0 || total > Self::BITS {
                continue;
            }
            let mut literals = first.literals() | second.literals() << 8;
            let (mut length, mut count) = (total, 2);

            let third = table[index >> length];
            if third.literal_count() > 0 && length + third.code_length() <= Self::BITS {
                literals |= third.literals() << 16;
                length += third.code_length();
                count = 3;
            }
            table[index] = Entry(length | count << 6 | literals << 8);
        }
    }

    /// Returns the entry of the next symbol. There must be enough bits in the buffer.
    #[inline(always)]
    fn peek(&self, reader: &BitReader<'_>) -> Entry {
        // SAFETY: there are always at least `SIZE` entries once this is built, and it is a power of 2
        unsafe {
            *self
                .entries
                .get_unchecked(reader.buffer as usize & (SIZE - 1))
        }
    }

    /// Consumes the code of an entry returned by [`Self::peek`], along with looking it up in the subtable.
    #[inline(always)]
    fn resolve(&self, reader: &mut BitReader<'_>, entry: Entry) -> Entry {
        reader.consume(entry.code_length());
        if entry.kind() != Entry::SUBTABLE || entry.literal_count() > 0 {
            return entry;
        }
        let entry = self.entries[entry.value() + reader.peek(entry.extra()) as usize];
        reader.consume(entry.code_length());
        entry
    }
}

struct Output {
    data: Vec<u8>,
    len: usize,
    limit: usize,
}

impl Output {
    /// Copies bytes from earlier in the output. This can write up to 16 bytes more than `len`.
    ///
    /// # Safety
    /// * `distance` must be between 1 and `self.len`.
    /// * There must be enough capacity for `len`, and 16 more bytes.
    #[inline(always)]
    unsafe fn copy_match(&mut self, distance: usize, len: usize) {
        let target = self.data.as_mut_ptr().add(self.len);
        let source = target.sub(distance);
        let end = target.add(len);
        self.len += len;

        if distance >= 16 {
            let (mut source, mut target) = (source, target);
            while target < end {
                target
                    .cast::<[u8; 16]>()
                    .write(source.cast::<[u8; 16]>().read());
                source = source.add(16);
                target = target.add(16);
            }
        } else if distance == 1 {
            let mut target = target;
            let value = [*source; 16];
            while target < end {
                target.cast::<[u8; 16]>().write(value);
                target = target.add(16);
            }
        } else {
            for i in 0..len {
                *target.add(i) = *source.add(i);
            }
        }
    }
}

/// Decompresses a zlib stream. The result has at most `limit` bytes, and everything after that is ignored.
///
/// This does not verify the checksum, because everything that contains such a stream already has another one.
pub fn inflate_zlib(data: &[u8], limit: usize) -> DecodeResult<Vec<u8>> {
    let [method, flags, stream @ ..] = data else {
        return Err("unexpected end of compressed data");
    };
    if method & 15 != 8 || method >> 4 > 7 || u16::from_be_bytes([*method, *flags]) % 31 != 0 {
        return Err("invalid zlib header");
    }
    if flags & 0x20 != 0 {
        return Err("zlib dictionaries are not supported");
    }

    let mut reader = BitReader::new(stream);
    let mut output = Output {
        // This is a multiple of the size of all common pixels, which allows for reusing the allocation
        data: Vec::with_capacity((limit + SLACK).next_multiple_of(24)),
        len: 0,
        limit,
    };
    inflate(&mut reader, &mut output)?;
    // SAFETY: `len` is how many bytes were written, all of which are within the capacity
    unsafe { output.data.set_len(output.len.min(limit)) };
    Ok(output.data)
}

/// Decompresses all blocks, and returns whether everything was decompressed.
fn inflate(reader: &mut BitReader<'_>, output: &mut Output) -> DecodeResult<bool> {
    let mut literals = Table::<{ 1 << LITERAL_BITS }>::new();
    let mut distances = Table::<{ 1 << DISTANCE_BITS }>::new();

    loop {
        let is_last = reader.read(1) == 1;
        match reader.read(2) {
            0 => {
                if !copy_stored(reader, output)? {
                    return Ok(false);
                }
            }
            kind @ (1 | 2) => {
                let mut lengths = [0; 320];
                let (literal_count, distance_count) = if kind == 1 {
                    lengths[..144].fill(8);
                    lengths[144..256].fill(9);
                    lengths[256..280].fill(7);
                    lengths[280..288].fill(8);
                    lengths[288..].fill(5);
                    (288, 32)
                } else {
                    read_lengths(reader, &mut lengths)?
                };
                let (literal_lengths, distance_lengths) =
                    lengths[..literal_count + distance_count].split_at(literal_count);

                literals.build(literal_lengths, |symbol, length| match symbol {
                    0..=255 => Entry::literal(symbol as u32, length),
                    256 => Entry::new(Entry::END, length, 0, 0),
                    257..=285 => Entry::new(
                        Entry::VALUE,
                        length,
                        LENGTH_EXTRA[symbol - 257] as u32,
                        LENGTH_BASE[symbol - 257] as u32,
                    ),
                    _ => Entry::new(Entry::INVALID, length, 0, 0),
                })?;
                literals.combine_literals();
                distances.build(distance_lengths, |symbol, length| {
                    if symbol >= DISTANCE_BASE.len() {
                        return Entry::new(Entry::INVALID, length, 0, 0);
                    }
                    let (extra, base) = (DISTANCE_EXTRA[symbol], DISTANCE_BASE[symbol]);
                    Entry::new(Entry::VALUE, length, extra as u32, base as u32)
                })?;
                if !inflate_block(reader, output, &literals, &distances)? {
                    return Ok(false);
                }
            }
            _ => return Err("invalid block type"),
        }
        if reader.is_exhausted() {
            return Err("unexpected end of compressed data");
        }
        if is_last {
            return Ok(true);
        }
    }
}

fn copy_stored(reader: &mut BitReader<'_>, output: &mut Output) -> DecodeResult<bool> {
    const END: &str = "unexpected end of compressed data";

    let start = reader.align().ok_or(END)?;
    let header = reader.bytes(start, 4).ok_or(END)?;
    let len = u16::from_le_bytes([header[0], header[1]]);
    if len != !u16::from_le_bytes([header[2], header[3]]) {
        return Err("invalid length of uncompressed block");
    }
    let bytes = reader.bytes(start + 4, len as usize).ok_or(END)?;
    let copied = bytes.len().min(output.limit - output.len);
    // SAFETY: the capacity is larger than the limit, and the output cannot overlap with the input
    unsafe {
        let target = output.data.as_mut_ptr().add(output.len);
        target.copy_from_nonoverlapping(bytes.as_ptr(), copied);
    }
    output.len += copied;
    reader.seek(start + 4 + bytes.len());
    Ok(copied == bytes.len())
}

/// Reads the lengths of the codes in a dynamic block, returning how many symbols and distances there are.
fn read_lengths(
    reader: &mut BitReader<'_>,
    lengths: &mut [u8; 320],
) -> DecodeResult<(usize, usize)> {
    let literal_count = reader.read(5) as usize + 257;
    let distance_count = reader.read(5) as usize + 1;
    let code_count = reader.read(4) as usize + 4;

    let mut code_lengths = [0; 19];
    for &symbol in &CODE_LENGTH_ORDER[..code_count] {
        code_lengths[symbol as usize] = reader.read(3) as u8;
    }
    let mut codes = Table::<128>::new();
    codes.build(&code_lengths, |symbol, length| {
        Entry::new(Entry::VALUE, length, 0, symbol as u32)
    })?;

    let total = literal_count + distance_count;
    let mut position = 0;
    while position < total {
        reader.refill();
        let entry = codes.peek(reader);
        if entry.kind() == Entry::INVALID || reader.is_exhausted() {
            return Err("invalid code length");
        }
        reader.consume(entry.code_length());

        let (value, count) = match entry.value() {
            16 if position == 0 => return Err("there is no code length to repeat"),
            16 => (lengths[position - 1], reader.take(2) + 3),
            17 => (0, reader.take(3) + 3),
            18 => (0, reader.take(7) + 11),
            length => (length as u8, 1),
        };
        let end = position + count as usize;
        if end > total {
            return Err("too many code lengths");
        }
        lengths[position..end].fill(value);
        position = end;
    }
    if lengths[256] == 0 {
        return Err("block has no end");
    }
    Ok((literal_count, distance_count))
}

/// Decompresses as much of a block as possible while there is enough input and space left to not have to check
/// for that all the time. Returns whether the end of the block was reached.
#[inline(always)]
fn inflate_fast(
    reader: &mut BitReader<'_>,
    output: &mut Output,
    literals: &Table<{ 1 << LITERAL_BITS }>,
    distances: &Table<{ 1 << DISTANCE_BITS }>,
) -> DecodeResult<bool> {
    let limit = output.limit.saturating_sub(MAX_MATCH + 13);
    if reader.is_exhausted() {
        return Ok(false);
    }

    while output.len < limit && reader.can_refill_fast() {
        reader.refill_fast();

        // There are at least 56 bits, which is enough for 4 lookups
        let mut entry = literals.peek(reader);
        let mut lookups = 0;
        while entry.literal_count() > 0 {
            // SAFETY: at most 12 literals are written, and there is space for more than that
            unsafe {
                let end = output.data.as_mut_ptr().add(output.len);
                end.cast::<[u8; 4]>().write(entry.literals().to_le_bytes());
            }
            output.len += entry.literal_count();
            reader.consume(entry.code_length());
            lookups += 1;
            if lookups == 4 {
                break;
            }
            entry = literals.peek(reader);
        }
        if lookups == 4 {
            continue;
        }
        if lookups > 0 {
            if !reader.can_refill_fast() {
                // What was peeked is not consumed yet
                break;
            }
            reader.refill_fast();
        }

        // Lengths take up to 20 bits, and distances up to 28
        let entry = literals.resolve(reader, entry);
        if entry.literal_count() > 0 {
            // SAFETY: same as above
            unsafe {
                let end = output.data.as_mut_ptr().add(output.len);
                end.write(entry.literals() as u8);
            }
            output.len += 1;
            continue;
        }
        match entry.kind() {
            Entry::VALUE => (),
            Entry::END => return Ok(true),
            _ => return Err("invalid symbol"),
        }
        let len = entry.value() + reader.take(entry.extra()) as usize;

        let entry = distances.peek(reader);
        let entry = distances.resolve(reader, entry);
        if entry.kind() != Entry::VALUE {
            return Err("invalid distance");
        }
        let distance = entry.value() + reader.take(entry.extra()) as usize;
        if distance > output.len {
            return Err("distance is too far back");
        }
        // SAFETY: the distance was just checked, and there is space for the longest match and more
        unsafe { output.copy_match(distance, len) };
    }
    Ok(false)
}

/// Returns `false` if the limit of the output was reached.
fn inflate_block(
    reader: &mut BitReader<'_>,
    output: &mut Output,
    literals: &Table<{ 1 << LITERAL_BITS }>,
    distances: &Table<{ 1 << DISTANCE_BITS }>,
) -> DecodeResult<bool> {
    // Keeping these in local variables allows for them to stay in registers
    let mut fast_reader = reader.clone();
    let result = inflate_fast(&mut fast_reader, output, literals, distances);
    *reader = fast_reader;
    if result? {
        return Ok(true);
    }

    // Everything at the end of the input or output has to be checked
    loop {
        reader.refill();
        let entry = literals.peek(reader);
        let (entry, literal) = if entry.literal_count() > 0 {
            (entry, true)
        } else {
            let entry = literals.resolve(reader, entry);
            (Entry(entry.0 & !63), entry.literal_count() > 0)
        };
        if literal {
            reader.consume(entry.code_length());
            for byte in &entry.literals().to_le_bytes()[..entry.literal_count()] {
                if output.len == output.limit {
                    return Ok(false);
                }
                // SAFETY: the capacity is larger than the limit
                unsafe { output.data.as_mut_ptr().add(output.len).write(*byte) };
                output.len += 1;
            }
            if reader.is_exhausted() {
                return Err("unexpected end of compressed data");
            }
            continue;
        }

        match entry.kind() {
            Entry::VALUE => (),
            Entry::END => return Ok(true),
            _ => return Err("invalid symbol"),
        }
        let len = entry.value() + reader.take(entry.extra()) as usize;
        let entry = distances.peek(reader);
        let entry = distances.resolve(reader, entry);
        if entry.kind() != Entry::VALUE {
            return Err("invalid distance");
        }
        let distance = entry.value() + reader.take(entry.extra()) as usize;
        if reader.is_exhausted() {
            return Err("unexpected end of compressed data");
        }
        if distance > output.len {
            return Err("distance is too far back");
        }
        let available = output.limit - output.len;
        // SAFETY: the distance was just checked, and the capacity has more than 16 bytes after the limit
        unsafe { output.copy_match(distance, len.min(available)) };
        if len > available {
            return Ok(false);
        }
    }
}
