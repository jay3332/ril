//! Compresses data into zlib streams.

use super::{
    bits::BitWriter,
    checksum::adler32,
    huffman::{assign_codes, code_lengths},
    inflate::{CODE_LENGTH_ORDER, LENGTH_BASE, LENGTH_EXTRA},
    matching_bytes,
};

/// How much effort is put into compressing data.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Level {
    /// Does not compress anything.
    Stored,
    /// Finds runs of zeros, and matches in the parts where a quick search finds enough of them.
    Fast,
    /// Finds matches by following chains of previous occurrences.
    Matches {
        /// How many previous occurrences to look at.
        depth: u32,
        /// Do not search for better matches than ones that are this long.
        good_length: usize,
    },
}

const MAX_MATCH: usize = 258;
const WINDOW: usize = 32768;
/// Short enough for 4 literals to fit into the buffer.
const MAX_LITERAL_BITS: usize = 14;
const END: usize = 256;

/// The symbol and the amount of additional bits for each length, starting from 3.
const LENGTH_SYMBOLS: [(u8, u8); 256] = {
    let mut symbols = [(0, 0); 256];
    let mut symbol = 0;
    while symbol < 29 {
        let mut length = LENGTH_BASE[symbol] as usize;
        while length < 259 {
            symbols[length - 3] = (symbol as u8, LENGTH_EXTRA[symbol]);
            length += 1;
        }
        symbol += 1;
    }
    symbols
};

/// Returns the symbol of a distance, along with the additional bits and how many of them there are.
#[inline]
const fn distance_symbol(distance: usize) -> (usize, u32, u32) {
    let value = distance as u32 - 1;
    if value < 4 {
        return (value as usize, 0, 0);
    }
    let extra = 30 - value.leading_zeros();
    let symbol = (extra * 2 + 2 + (value >> extra & 1)) as usize;
    (symbol, value & ((1 << extra) - 1), extra)
}

/// Compresses the data as a zlib stream, and adds it to the output.
pub fn deflate_zlib(data: &[u8], level: Level, out: Vec<u8>) -> Vec<u8> {
    if level == Level::Fast {
        let mut deflater = FastDeflater::new(data.len(), out);
        if data.is_empty() {
            deflater.add(0, true, None, |_| ());
        }
        let mut chunks = data.chunks(FastDeflater::CHUNK).peekable();
        while let Some(chunk) = chunks.next() {
            let fill = |buffer: &mut [u8]| buffer.copy_from_slice(chunk);
            deflater.add(chunk.len(), chunks.peek().is_none(), None, fill);
        }
        return deflater.finish();
    }

    let mut out = out;
    // Memory that ends up not being used is never touched, while growing the output copies it many times
    out.reserve(data.len() / 2 + 64);
    out.extend_from_slice(&[0x78, 0x9C]);

    let mut writer = BitWriter::new(out);
    match level {
        Level::Stored | Level::Fast => write_stored(&mut writer, data, true),
        Level::Matches { depth, good_length } => {
            compress_matches(&mut writer, data, depth, good_length);
        }
    }
    let mut out = writer.finish();
    out.extend_from_slice(&adler32(1, data).to_be_bytes());
    out
}

fn write_stored(writer: &mut BitWriter, data: &[u8], is_last: bool) {
    let mut blocks = data.chunks(0xFFFF).peekable();
    if blocks.peek().is_none() {
        blocks = [].chunks(1).peekable();
        writer.write(u64::from(is_last), 3);
        writer.align().extend_from_slice(&[0, 0, 0xFF, 0xFF]);
    }
    while let Some(block) = blocks.next() {
        writer.write(u64::from(is_last && blocks.peek().is_none()), 3);
        let out = writer.align();
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
}

/// The codes of a block, where the length of each code is stored in the upper bits.
struct Codes {
    literals: [u32; 288],
    distances: [u32; 32],
}

const LENGTH_SHIFT: u32 = 16;

#[inline(always)]
const fn split_code(code: u32) -> (u64, u32) {
    ((code & 0xFFFF) as u64, code >> LENGTH_SHIFT)
}

/// Writes the header of a dynamic block based on how often each symbol is used.
fn write_header(
    writer: &mut BitWriter,
    literals: &mut [u32; 288],
    distances: &mut [u32; 32],
    is_last: bool,
) -> Codes {
    literals[END] = 1;
    // Some decoders do not support blocks without any distances
    if distances.iter().all(|&frequency| frequency == 0) {
        distances[0] = 1;
    }

    let mut lengths = [0; 320];
    let (literal_lengths, distance_lengths) = lengths.split_at_mut(288);
    code_lengths(literals, MAX_LITERAL_BITS, literal_lengths);
    code_lengths(distances, MAX_LITERAL_BITS, distance_lengths);

    let to_codes = |lengths: &[u8], out: &mut [u32]| {
        let mut codes = [0; 288];
        assign_codes(lengths, &mut codes);
        for ((out, code), &length) in out.iter_mut().zip(codes).zip(lengths) {
            *out = u32::from(code) | u32::from(length) << LENGTH_SHIFT;
        }
    };
    let mut codes = Codes {
        literals: [0; 288],
        distances: [0; 32],
    };
    to_codes(literal_lengths, &mut codes.literals);
    to_codes(distance_lengths, &mut codes.distances);

    let used = |lengths: &[u8]| lengths.iter().rposition(|&length| length > 0).unwrap_or(0) + 1;
    let (literal_count, distance_count) = (used(literal_lengths).max(257), used(distance_lengths));
    lengths.copy_within(288..288 + distance_count, literal_count);
    write_lengths(
        writer,
        &lengths[..literal_count + distance_count],
        literal_count,
        is_last,
    );
    codes
}

/// Writes the lengths of all codes, which are compressed as well.
fn write_lengths(writer: &mut BitWriter, lengths: &[u8], literal_count: usize, is_last: bool) {
    // The symbols, and the additional bits of each one
    let mut symbols = Vec::with_capacity(lengths.len());
    let mut rest = lengths;
    while let Some(&length) = rest.first() {
        let mut run = rest.iter().take_while(|&&other| other == length).count();
        rest = &rest[run..];
        if length != 0 {
            symbols.push((length, 0, 0));
            run -= 1;
        }
        while run >= 3 {
            let (symbol, min, max, bits) = match (length, run) {
                (0, 11..) => (18, 11, 138, 7),
                (0, _) => (17, 3, 10, 3),
                _ => (16, 3, 6, 2),
            };
            let count = run.min(max);
            symbols.push((symbol, (count - min) as u8, bits));
            run -= count;
        }
        symbols.extend(std::iter::repeat_n((length, 0, 0), run));
    }

    let mut frequencies = [0; 19];
    for (symbol, ..) in &symbols {
        frequencies[*symbol as usize] += 1;
    }
    let (mut code_lengths_, mut codes) = ([0; 19], [0; 19]);
    code_lengths(&frequencies, 7, &mut code_lengths_);
    assign_codes(&code_lengths_, &mut codes);

    let count = CODE_LENGTH_ORDER
        .iter()
        .rposition(|&symbol| code_lengths_[symbol as usize] > 0)
        .map_or(4, |last| (last + 1).max(4));
    writer.write(u64::from(is_last) | 2 << 1, 3);
    writer.write((literal_count - 257) as u64, 5);
    writer.write((lengths.len() - literal_count - 1) as u64, 5);
    writer.write((count - 4) as u64, 4);
    for &symbol in &CODE_LENGTH_ORDER[..count] {
        writer.write(u64::from(code_lengths_[symbol as usize]), 3);
    }
    for (symbol, extra, extra_bits) in symbols {
        let symbol = symbol as usize;
        writer.write(u64::from(codes[symbol]), u32::from(code_lengths_[symbol]));
        writer.write(u64::from(extra), extra_bits);
    }
}

/// Returns how many zeros there are at the start.
#[inline(always)]
fn count_zeros(data: &[u8]) -> usize {
    const LANES: usize = 32;

    // Most runs are short, but the ones in images without many details can be of entire rows
    let mut count = 0;
    for chunk in data.chunks_exact(LANES) {
        if chunk.iter().fold(0, |all, &byte| all | byte) != 0 {
            break;
        }
        count += LANES;
    }
    for word in data[count..].chunks_exact(8) {
        let word = u64::from_le_bytes(word.try_into().unwrap());
        if word != 0 {
            return count + word.trailing_zeros() as usize / 8;
        }
        count += 8;
    }
    count + data[count..].iter().take_while(|&&byte| byte == 0).count()
}

/// Splits off everything before the next run of zeros, and returns it along with the length of that run.
///
/// Only runs that take up at least 8 bytes after a multiple of 8 bytes are found.
#[inline(always)]
fn next_run<'a>(data: &mut &'a [u8]) -> (&'a [u8], usize) {
    let words = data.chunks_exact(8);
    let count = words.len();
    let literals = words
        .take_while(|word| u64::from_ne_bytes((*word).try_into().unwrap()) != 0)
        .count();
    if literals == count {
        return (std::mem::take(data), 0);
    }
    let (literals, rest) = data.split_at(literals * 8);
    let run = 8 + count_zeros(&rest[8..]);
    *data = &rest[run..];
    (literals, run)
}

/// Splits the length of a run into matches, which can never leave less than 3 bytes remaining.
#[inline(always)]
fn split_run(mut run: usize, mut f: impl FnMut(usize)) {
    while run > 0 {
        let length = match run {
            0..=MAX_MATCH => run,
            259 | 260 => MAX_MATCH - 3,
            _ => MAX_MATCH,
        };
        f(length);
        run -= length;
    }
}

/// Combines the codes of 4 literals.
#[inline(always)]
const fn combine_literals(table: &[u32; 288], literals: [u8; 4]) -> (u64, u32) {
    // Combining these first is faster than adding each one, as that has to be done in order
    let (code_0, bits_0) = split_code(table[literals[0] as usize]);
    let (code_1, bits_1) = split_code(table[literals[1] as usize]);
    let (code_2, bits_2) = split_code(table[literals[2] as usize]);
    let (code_3, bits_3) = split_code(table[literals[3] as usize]);
    let (first, first_bits) = (code_0 | code_1 << bits_0, bits_0 + bits_1);
    let (second, second_bits) = (code_2 | code_3 << bits_2, bits_2 + bits_3);
    (first | second << first_bits, first_bits + second_bits)
}

#[inline(always)]
fn write_literals(writer: &mut BitWriter, table: &[u32; 288], literals: &[u8]) {
    let (chunks, rest) = literals.split_at(literals.len() / 4 * 4);
    writer.write_all(chunks.chunks_exact(4), |chunk| {
        combine_literals(table, chunk.try_into().unwrap())
    });
    for &byte in rest {
        let (code, bits) = split_code(table[byte as usize]);
        writer.write(code, bits);
    }
}

#[inline(always)]
fn write_match(writer: &mut BitWriter, codes: &Codes, length: usize, distance: usize) {
    let (symbol, extra_bits) = LENGTH_SYMBOLS[length - 3];
    let (code, bits) = split_code(codes.literals[symbol as usize + 257]);
    let extra = length as u64 - u64::from(LENGTH_BASE[symbol as usize]);
    writer.add(code, bits);
    writer.add(extra, u32::from(extra_bits));

    let (symbol, extra, extra_bits) = distance_symbol(distance);
    let (code, bits) = split_code(codes.distances[symbol]);
    writer.add(code, bits);
    writer.write(u64::from(extra), extra_bits);
}

fn write_end(writer: &mut BitWriter, codes: &Codes) {
    let (code, bits) = split_code(codes.literals[END]);
    writer.write(code, bits);
}

/// Compresses data with [`Level::Fast`], without needing all of it at once.
///
/// Working on small parts that stay in the cache is a lot faster than going through all of the data multiple
/// times, and does not need as much memory.
pub struct FastDeflater {
    writer: BitWriter,
    finder: FastFinder,
    /// What matches can refer to, followed by the current chunk.
    buffer: Vec<u8>,
    /// The size of the part of the buffer that was already compressed.
    window: usize,
    checksum: u32,
}

impl FastDeflater {
    /// About how much data should be added at once.
    ///
    /// Different parts of an image work better with different codes, but storing those takes up space.
    pub const CHUNK: usize = 256 * 1024;

    /// Starts a stream for about as much data as the given length, which is added to the output.
    pub fn new(len: usize, mut out: Vec<u8>) -> Self {
        // Memory that ends up not being used is never touched, while growing the output copies it many times
        out.reserve(len / 2 + 64);
        out.extend_from_slice(&[0x78, 0x01]);
        Self {
            writer: BitWriter::new(out),
            finder: FastFinder::new(),
            buffer: Vec::new(),
            window: 0,
            checksum: 1,
        }
    }

    /// Compresses a chunk with the given length, which is written to a slice by the function. That slice can
    /// already contain anything.
    ///
    /// Whether to search for matches is estimated, unless it is known that there are a lot of them. In that
    /// case, `repetition` is the size of whatever gets repeated, such as a pixel.
    pub fn add(
        &mut self,
        len: usize,
        is_last: bool,
        repetition: Option<usize>,
        fill: impl FnOnce(&mut [u8]),
    ) {
        let keep = self.window.min(WINDOW);
        self.buffer.copy_within(self.window - keep..self.window, 0);
        let end = keep + len;
        if self.buffer.len() < end {
            self.buffer.resize(end, 0);
        }
        let chunk = &mut self.buffer[keep..end];
        fill(chunk);
        self.checksum = adler32(self.checksum, chunk);
        compress_fast(
            &mut self.writer,
            &mut self.finder,
            &self.buffer[..end],
            keep,
            is_last,
            repetition,
        );
        self.window = end;
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = self.writer.finish();
        out.extend_from_slice(&self.checksum.to_be_bytes());
        out
    }
}

multiversion! {
fn compress_fast(
    writer: &mut BitWriter,
    finder: &mut FastFinder,
    data: &[u8],
    start: usize,
    is_last: bool,
    repetition: Option<usize>,
) {
    if finder.is_worth_it(data, start, repetition) {
        finder.find_all(data, start, start, data.len(), repetition.unwrap_or(1));
        finder.write_block(writer, data, start, is_last);
    } else {
        write_runs(writer, &data[start..], is_last);
    }
    finder.offset = finder.offset.wrapping_add((data.len() - start) as u32);
}
}

/// Literals that are followed by a match.
struct Sequence {
    literals: u32,
    length: u16,
    distance: u16,
}

/// Finds matches by only looking at the last occurrence of something.
///
/// All positions are relative to the start of the buffer, except for the ones in `heads`.
struct FastFinder {
    /// The last position of each hash. These can be outdated or wrap around, so matches have to be checked.
    heads: Vec<u32>,
    /// How much data there was before the current chunk.
    offset: u32,
    sequences: Vec<Sequence>,
    counts: [[u32; 256]; 4],
    lengths: [u32; 32],
    distances: [u32; 32],
}

/// Returns the next [`FastFinder::MIN_MATCH`] bytes. There must be at least 8 bytes left.
#[inline(always)]
fn load_word(data: &[u8], position: usize) -> u64 {
    u64::from_le_bytes(*data[position..].first_chunk().unwrap()) << 16
}

impl FastFinder {
    const HASH_BITS: u32 = 14;
    /// Shorter matches often take up more space than literals.
    const MIN_MATCH: usize = 6;

    const fn new() -> Self {
        Self {
            heads: Vec::new(),
            offset: 0,
            sequences: Vec::new(),
            counts: [[0; 256]; 4],
            lengths: [0; 32],
            distances: [0; 32],
        }
    }

    /// Returns the last position that has the same hash.
    #[inline(always)]
    fn replace(&mut self, position: u32, word: u64) -> u32 {
        let hash = word.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - Self::HASH_BITS);
        std::mem::replace(&mut self.heads[hash as usize], position)
    }

    /// Estimates how much smaller a small part of a block would be with matches.
    #[inline(always)]
    fn is_worth_it(&mut self, data: &[u8], start: usize, repetition: Option<usize>) -> bool {
        const PROBE: usize = 16 * 1024;
        /// How many bits a match takes up on average.
        const MATCH_BITS: f32 = 22.0;

        let end = data.len();
        if end - start < 64 || end > u32::MAX as usize {
            return false;
        }
        if self.heads.is_empty() {
            self.heads = vec![0; 1 << Self::HASH_BITS];
        }
        if repetition.is_some() {
            return true;
        }
        let middle = start + (end - start) / 2;
        let (from, to) = (
            middle.saturating_sub(PROBE / 2).max(start),
            end.min(middle + PROBE / 2),
        );
        // There is not much to gain if almost everything is a part of runs already
        let zeros = data[from..to].iter().filter(|&&byte| byte == 0);
        if zeros.count() > (to - from) / 128 * 127 {
            return false;
        }

        self.find_all(data, start, from, to, 1);
        // Runs of zeros do not need any of this to be found, so these are left out
        let mut frequencies = [0; 256];
        let (mut position, mut matches, mut matched) = (from, 0, 0);
        for sequence in &self.sequences {
            let start = position + sequence.literals as usize;
            let end = start + sequence.length as usize;
            let is_zero = data[start..end].iter().all(|&byte| byte == 0);
            for &byte in &data[position..if is_zero { start } else { end }] {
                frequencies[byte as usize] += 1;
            }
            if !is_zero {
                matches += 1;
                matched += end - start;
            }
            position = end;
        }
        let bits = entropy(&frequencies);
        let total = frequencies.iter().sum::<u32>().max(1);
        let saved = bits * matched as f32 / total as f32 - matches as f32 * MATCH_BITS;
        saved > bits / 6.0 && matched > matches * 16
    }

    #[inline(always)]
    fn find_all(&mut self, data: &[u8], chunk: usize, start: usize, end: usize, step: usize) {
        // What has to be added to a position to get the one that is stored
        let offset = self.offset.wrapping_sub(chunk as u32);
        self.sequences.clear();
        self.counts = [[0; 256]; 4];
        self.lengths = [0; 32];
        self.distances = [0; 32];
        // The hash uses 8 bytes, even though 2 of them are ignored
        let last = end.saturating_sub(8);
        let (mut position, mut written) = (start, start);
        while position < last {
            let word = load_word(data, position);
            let current = offset.wrapping_add(position as u32);
            let distance = current.wrapping_sub(self.replace(current, word)) as usize;
            // Positions that are outside of the buffer wrap around to large ones
            let is_near = distance.wrapping_sub(1) < WINDOW.min(position);
            let mut candidate = if is_near { position - distance } else { 0 };
            let is_match = is_near & (load_word(data, candidate) == word);
            if !is_match {
                // Skip over data that does not have any matches
                position += step + (position - written) / 32;
                continue;
            }
            let mut length = Self::MIN_MATCH
                + matching_bytes(
                    &data[candidate + Self::MIN_MATCH..candidate + end - position],
                    &data[position + Self::MIN_MATCH..end],
                );

            while position > written && candidate > 0 && data[position - 1] == data[candidate - 1] {
                position -= 1;
                candidate -= 1;
                length += 1;
            }
            let mut literals = position - written;
            if literals > 0 {
                count_bytes(&mut self.counts, &data[written..position]);
            }
            let distance = position - candidate;
            position += length;
            written = position;
            split_run(length, |length| {
                self.lengths[LENGTH_SYMBOLS[length - 3].0 as usize] += 1;
                self.distances[distance_symbol(distance).0] += 1;
                self.sequences.push(Sequence {
                    literals: std::mem::take(&mut literals) as u32,
                    length: length as u16,
                    // The largest distance would not fit into 16 bits otherwise
                    distance: (distance - 1) as u16,
                });
            });
            if position < last {
                let current = offset.wrapping_add(position as u32 - 2);
                self.replace(current, load_word(data, position - 2));
            }
        }
        count_bytes(&mut self.counts, &data[written..end]);
        // There is nothing that follows the last literals
        self.sequences.push(Sequence {
            literals: (end - written) as u32,
            length: 0,
            distance: 0,
        });
    }

    #[inline(always)]
    fn write_block(&self, writer: &mut BitWriter, data: &[u8], start: usize, is_last: bool) {
        let mut literals = [0; 288];
        literals[257..].copy_from_slice(&self.lengths[..31]);
        let mut distances = self.distances;
        for (symbol, frequency) in literals[..256].iter_mut().enumerate() {
            *frequency = self.counts.iter().map(|counts| counts[symbol]).sum();
        }

        let codes = write_header(writer, &mut literals, &mut distances, is_last);
        // The codes of all lengths along with their additional bits, so that these are only combined once
        let lengths: [u32; 256] = std::array::from_fn(|i| {
            let (symbol, extra_bits) = LENGTH_SYMBOLS[i];
            let (code, bits) = split_code(codes.literals[symbol as usize + 257]);
            let extra = (i + 3) as u32 - u32::from(LENGTH_BASE[symbol as usize]);
            code as u32 | extra << bits | (bits + u32::from(extra_bits)) << 24
        });

        let mut position = start;
        for sequence in &self.sequences {
            let end = position + sequence.literals as usize;
            if end > position {
                write_literals(writer, &codes.literals, &data[position..end]);
            }
            position = end + sequence.length as usize;
            if sequence.length > 0 {
                let length = lengths[sequence.length as usize - 3];
                writer.add(u64::from(length & 0xFF_FFFF), length >> 24);
                let (symbol, extra, extra_bits) = distance_symbol(sequence.distance as usize + 1);
                let (code, bits) = split_code(codes.distances[symbol]);
                writer.write(code | u64::from(extra) << bits, bits + extra_bits);
            }
        }
        write_end(writer, &codes);
    }
}

/// Counts how often each byte is used, spread across multiple tables.
///
/// This is a lot faster than a single one if the same counter is updated many times in a row.
#[inline(always)]
pub fn count_bytes(counts: &mut [[u32; 256]; 4], data: &[u8]) {
    let mut chunks = data.chunks_exact(4);
    for chunk in &mut chunks {
        for (counts, &byte) in counts.iter_mut().zip(chunk) {
            counts[byte as usize] += 1;
        }
    }
    for &byte in chunks.remainder() {
        counts[0][byte as usize] += 1;
    }
}

/// Writes a block where runs of zeros are the only matches.
#[inline(always)]
fn write_runs(writer: &mut BitWriter, block: &[u8], is_last: bool) {
    /// Only a part of the data is used to estimate how often each symbol is used.
    const SAMPLE: usize = 1024;
    const SAMPLE_EVERY: usize = 8;

    let mut counts = [[0_u32; 256]; 4];
    let mut lengths = [0_u32; 32];
    let mut distances = [0; 32];
    let interval = if block.len() > SAMPLE * SAMPLE_EVERY * 4 {
        SAMPLE * SAMPLE_EVERY
    } else {
        SAMPLE
    };
    for sample in block.chunks(interval) {
        let mut rest = &sample[..sample.len().min(SAMPLE)];
        while !rest.is_empty() {
            let (literals, run) = next_run(&mut rest);
            count_bytes(&mut counts, literals);
            if run > 0 {
                counts[0][0] += 1;
                split_run(run - 1, |length| {
                    lengths[LENGTH_SYMBOLS[length - 3].0 as usize] += 1;
                });
            }
        }
    }

    // Anything could be in the parts that were skipped, so every symbol needs to have a code
    let mut literals = [0; 288];
    for (symbol, frequency) in literals.iter_mut().enumerate() {
        *frequency = match symbol {
            0..=255 => counts.iter().map(|counts| counts[symbol]).sum::<u32>() * 4 + 1,
            END => 1,
            257..=285 => lengths[symbol - 257] * 4 + 1,
            _ => 0,
        };
    }

    let codes = write_header(writer, &mut literals, &mut distances, is_last);
    let table = &codes.literals;
    let (distance_code, distance_bits) = split_code(codes.distances[0]);
    let mut rest = block;
    while !rest.is_empty() {
        let (literals, run) = next_run(&mut rest);
        write_literals(writer, table, literals);
        if run == 0 {
            continue;
        }
        // The first zero of a run is a literal as well
        let (code, bits) = split_code(table[0]);
        writer.write(code, bits);
        split_run(run - 1, |length| {
            let (symbol, extra_bits) = LENGTH_SYMBOLS[length - 3];
            let (code, bits) = split_code(table[symbol as usize + 257]);
            let extra = length as u64 - u64::from(LENGTH_BASE[symbol as usize]);
            writer.add(code, bits);
            writer.add(extra, u32::from(extra_bits));
            writer.write(distance_code, distance_bits);
        });
    }
    write_end(writer, &codes);
}

/// Finds previous occurrences of data.
struct Matcher<'a> {
    data: &'a [u8],
    /// The last position of each hash, plus one.
    heads: Vec<u32>,
    /// The position before each one that has the same hash, plus one.
    previous: Vec<u32>,
    depth: u32,
    good_length: usize,
}

impl<'a> Matcher<'a> {
    const HASH_BITS: u32 = 15;
    const MIN_MATCH: usize = 4;

    fn new(data: &'a [u8], depth: u32, good_length: usize) -> Self {
        Self {
            data,
            heads: vec![0; 1 << Self::HASH_BITS],
            previous: vec![0; WINDOW],
            depth,
            good_length,
        }
    }

    #[inline(always)]
    fn word(&self, position: usize) -> u32 {
        u32::from_le_bytes(*self.data[position..].first_chunk().unwrap())
    }

    /// Adds the given position, and returns the last one with the same hash.
    #[inline(always)]
    fn insert(&mut self, position: usize) -> u32 {
        if position + Self::MIN_MATCH > self.data.len() {
            return 0;
        }
        let hash = self.word(position).wrapping_mul(0x9E37_79B1) >> (32 - Self::HASH_BITS);
        let head = std::mem::replace(&mut self.heads[hash as usize], position as u32 + 1);
        self.previous[position % WINDOW] = head;
        head
    }

    /// Finds a match that is longer than the given length, starting from what [`Self::insert`] returned.
    #[inline]
    fn find(
        &self,
        position: usize,
        mut candidate: u32,
        longer_than: usize,
    ) -> Option<(usize, usize)> {
        let limit = (self.data.len() - position).min(MAX_MATCH);
        if limit <= longer_than || limit < Self::MIN_MATCH {
            return None;
        }
        let current = &self.data[position..position + limit];
        let first = self.word(position);
        let mut best = longer_than.max(Self::MIN_MATCH - 1);
        let mut found = None;

        for _ in 0..self.depth {
            let Some(start) = candidate.checked_sub(1).map(|start| start as usize) else {
                break;
            };
            if position - start > WINDOW {
                break;
            }
            let other = &self.data[start..start + limit];
            // Checking the first byte that has to be better skips most candidates
            if other[best] == current[best] && self.word(start) == first {
                let length = matching_bytes(other, current);
                if length > best {
                    best = length;
                    found = Some((length, position - start));
                    if length >= self.good_length || length == limit {
                        break;
                    }
                }
            }
            let next = self.previous[start % WINDOW];
            // Older entries were replaced by newer ones
            if next >= candidate {
                break;
            }
            candidate = next;
        }
        found
    }
}

/// Returns how many bits are needed if every symbol takes up as much space as it should ideally.
pub fn entropy(frequencies: &[u32]) -> f32 {
    let total = frequencies.iter().sum::<u32>() as f32;
    frequencies
        .iter()
        .filter(|&&frequency| frequency > 0)
        .map(|&frequency| frequency as f32 * (total / frequency as f32).log2())
        .sum()
}

/// The parts that a block is made up of.
struct Block {
    /// Literals, or lengths in the upper bits with a distance in the lower ones.
    tokens: Vec<u32>,
    literals: [u32; 288],
    distances: [u32; 32],
}

impl Block {
    /// How many tokens there are at most.
    const CAPACITY: usize = 48 * 1024;

    fn add_literal(&mut self, byte: u8) {
        self.tokens.push(u32::from(byte));
        self.literals[byte as usize] += 1;
    }

    fn add_match(&mut self, length: usize, distance: usize) {
        self.tokens.push((length << 16 | distance) as u32);
        self.literals[LENGTH_SYMBOLS[length - 3].0 as usize + 257] += 1;
        self.distances[distance_symbol(distance).0] += 1;
    }

    fn write(&mut self, writer: &mut BitWriter, data: &[u8], is_last: bool) {
        // Data that cannot be compressed would end up larger than before
        let bits = entropy(&self.literals) + entropy(&self.distances);
        if bits / 8.0 > data.len() as f32 {
            write_stored(writer, data, is_last);
        } else {
            let codes = write_header(writer, &mut self.literals, &mut self.distances, is_last);
            for &token in &self.tokens {
                let length = (token >> 16) as usize;
                if length == 0 {
                    let (code, bits) = split_code(codes.literals[token as usize]);
                    writer.write(code, bits);
                    continue;
                }

                write_match(writer, &codes, length, token as usize & 0xFFFF);
            }
            write_end(writer, &codes);
        }
        self.tokens.clear();
        self.literals.fill(0);
        self.distances.fill(0);
    }
}

fn compress_matches(writer: &mut BitWriter, data: &[u8], depth: u32, good_length: usize) {
    let mut matcher = Matcher::new(data, depth, good_length);
    let mut block = Block {
        tokens: Vec::with_capacity(Block::CAPACITY + 2),
        literals: [0; 288],
        distances: [0; 32],
    };

    let (mut position, mut block_start) = (0, 0);
    // The match at the current position, if it was already searched for
    let mut pending = None;
    while position < data.len() {
        let current = pending.take().unwrap_or_else(|| {
            let candidate = matcher.insert(position);
            matcher.find(position, candidate, 0)
        });

        if let Some((length, distance)) = current {
            // The next position could have an even longer match, for which a literal is worth it
            let mut next = None;
            let mut inserted = 1;
            if length < good_length && position + 1 < data.len() {
                let candidate = matcher.insert(position + 1);
                next = matcher.find(position + 1, candidate, length);
                inserted = 2;
            }
            if next.is_some() {
                block.add_literal(data[position]);
                position += 1;
                pending = Some(next);
            } else {
                block.add_match(length, distance);
                // Long matches are mostly found in repetitive data, where a few positions are enough
                let end = position + length;
                let start = if length < good_length {
                    position + inserted
                } else {
                    end - (length - inserted).min(8)
                };
                for position in start..end {
                    matcher.insert(position);
                }
                position += length;
            }
        } else {
            block.add_literal(data[position]);
            position += 1;
        }

        if block.tokens.len() >= Block::CAPACITY {
            block.write(writer, &data[block_start..position], position == data.len());
            block_start = position;
        }
    }
    if block_start < data.len() || data.is_empty() {
        block.write(writer, &data[block_start..], true);
    }
}

#[cfg(test)]
mod tests {
    use super::super::inflate::{inflate_zlib, DISTANCE_BASE, DISTANCE_EXTRA};
    use super::*;

    const LEVELS: [Level; 4] = [
        Level::Stored,
        Level::Fast,
        Level::Matches {
            depth: 8,
            good_length: 32,
        },
        Level::Matches {
            depth: 256,
            good_length: 258,
        },
    ];

    fn check(data: &[u8]) {
        for level in LEVELS {
            let compressed = deflate_zlib(data, level, Vec::new());
            assert_eq!(
                inflate_zlib(&compressed, data.len()).as_deref(),
                Ok(data),
                "{level:?}"
            );
        }
    }

    #[test]
    fn test_round_trip() {
        let mut state = 1_u32;
        let mut random = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state >> 16
        };
        for len in [0, 1, 2, 7, 8, 9, 100, 258, 259, 260, 261, 5000, 300_000] {
            check(&vec![0; len]);
            check(&(0..len).map(|_| random() as u8).collect::<Vec<_>>());
            check(
                &(0..len)
                    .map(|_| (random() & random() & random()) as u8)
                    .collect::<Vec<_>>(),
            );
            check(
                &(0..len)
                    .map(|i| (i / 100 * 7 % 13) as u8)
                    .collect::<Vec<_>>(),
            );
            // Runs of all kinds of lengths
            let mut data = Vec::new();
            while data.len() < len {
                data.resize(data.len() + random() as usize % 600, 0);
                data.extend((0..random() % 20).map(|i| i as u8));
            }
            check(&data);
        }
    }

    #[test]
    fn test_chunks() {
        // Matches have to work across chunks of all sizes, including ones that are smaller than the window
        let data = (0..200_000_u32)
            .map(|i| (i / 4 * i / 4 % 1009 % 7 * 30 + i % 4) as u8)
            .collect::<Vec<_>>();
        for sizes in [
            &[1, 5, 0, 30, 9][..],
            &[1000, 50_000],
            &[40_000],
            &[32_768, 3],
        ] {
            for repetition in [None, Some(1), Some(4)] {
                let mut deflater = FastDeflater::new(data.len(), Vec::new());
                let mut rest = &data[..];
                for &size in sizes.iter().cycle().take(100) {
                    let (chunk, next) = rest.split_at(size.min(rest.len()));
                    deflater.add(chunk.len(), false, repetition, |out| {
                        out.copy_from_slice(chunk);
                    });
                    rest = next;
                }
                deflater.add(rest.len(), true, repetition, |out| {
                    out.copy_from_slice(rest);
                });
                let compressed = deflater.finish();
                let result = inflate_zlib(&compressed, data.len());
                assert!(result.as_deref() == Ok(&data), "{sizes:?} {repetition:?}");
            }
        }
    }

    #[test]
    fn test_distance_symbols() {
        for distance in 1..=WINDOW {
            let (symbol, extra, bits) = distance_symbol(distance);
            assert_eq!(bits, u32::from(DISTANCE_EXTRA[symbol]));
            assert_eq!(
                usize::from(DISTANCE_BASE[symbol]) + extra as usize,
                distance
            );
        }
    }
}
