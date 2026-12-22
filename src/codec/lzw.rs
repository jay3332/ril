//! The variant of LZW that is used by GIFs.

use super::DecodeResult;

const MAX_BITS: u32 = 12;
const MAX_CODES: usize = 1 << MAX_BITS;

/// The string that a code stands for.
#[derive(Copy, Clone, Default)]
struct Entry {
    /// The first 8 bytes, starting from the least significant one.
    bytes: u64,
    /// Where the string can be found in the output, which is only needed if there are more than 8 bytes.
    start: u32,
    /// This is zero for the codes that do not stand for a string.
    len: u32,
}

/// Decodes exactly `len` bytes. Anything that comes after that is ignored.
pub fn decode(mut data: Vec<u8>, min_code_size: u8, len: usize) -> DecodeResult<Vec<u8>> {
    const TOO_SHORT: &str = "not enough image data";

    if !(1..=8).contains(&min_code_size) {
        return Err("invalid code size");
    }
    let bit_len = data.len() * 8;
    // Avoid allocating a lot of memory for small files that claim to be huge
    if len / MAX_CODES > bit_len / (min_code_size as usize + 1) {
        return Err(TOO_SHORT);
    }
    // This allows for always reading and writing 8 bytes at once
    data.resize(data.len() + 8, 0);
    let mut out = vec![0; len + 8];

    let clear = 1 << min_code_size;
    let mut table = [Entry::default(); MAX_CODES];
    for (i, entry) in table[..clear].iter_mut().enumerate() {
        entry.bytes = i as u64;
        entry.len = 1;
    }

    let mut bit = 0;
    let mut position = 0;
    let mut bits = min_code_size as u32 + 1;
    let mut next = clear + 2;
    let mut previous = Entry::default();
    while position < len {
        if bit + bits as usize > bit_len {
            return Err(TOO_SHORT);
        }
        let word = data[bit / 8..].first_chunk().unwrap();
        let code = (u64::from_le_bytes(*word) >> (bit % 8)) as usize & ((1 << bits) - 1);
        bit += bits as usize;

        // The new entry might already be used by this code, in which case it ends with its own first byte
        if previous.len > 0 && next < MAX_CODES {
            let source = if code == next { previous } else { table[code] };
            let mut bytes = previous.bytes;
            if previous.len < 8 {
                bytes |= (source.bytes & 255) << (previous.len * 8);
            }
            table[next] = Entry {
                bytes,
                start: previous.start,
                len: previous.len + 1,
            };
            if source.len > 0 {
                next += 1;
                if next == 1 << bits && bits < MAX_BITS {
                    bits += 1;
                }
            }
        }

        let mut entry = table[code];
        if entry.len == 0 || code >= next {
            if code == clear {
                bits = min_code_size as u32 + 1;
                next = clear + 2;
                previous = Entry::default();
                continue;
            }
            return Err(if code == clear + 1 {
                "too few pixels"
            } else {
                "invalid code"
            });
        }

        out[position..position + 8].copy_from_slice(&entry.bytes.to_le_bytes());
        if entry.len > 8 {
            copy(&mut out, entry.start as usize, position, entry.len as usize);
        }
        entry.start = position as u32;
        position += entry.len as usize;
        previous = entry;
    }

    out.truncate(len);
    Ok(out)
}

/// Copies everything after the first 8 bytes of a string that was already written before.
#[inline(always)]
fn copy(out: &mut [u8], start: usize, position: usize, len: usize) {
    // The strings can only overlap by a single byte, so they are always at least 8 bytes apart
    let end = (position + len).min(out.len() - 8);
    let distance = position - start;
    let mut i = position + 8;
    while i < end {
        let bytes: [u8; 8] = *out[i - distance..].first_chunk().unwrap();
        out[i..i + 8].copy_from_slice(&bytes);
        i += 8;
    }
}

/// Finds the code of a string from the code of everything except for its last byte.
///
/// Every entry consists of the code to look for, the last byte, and the resulting code.
struct Codes([u32; Self::LEN]);

impl Codes {
    const BITS: u32 = 13;
    const LEN: usize = 1 << Self::BITS;
    /// This never is a valid entry, as strings are not extended anymore once all codes are used.
    const EMPTY: u32 = u32::MAX;

    /// Returns the code, or adds the given one if there is none yet.
    #[inline(always)]
    const fn find_or_insert(&mut self, prefix: u32, byte: u8, new: u32) -> Option<u32> {
        let key = prefix << 8 | byte as u32;
        let mut index = (key.wrapping_mul(0x9E37_79B1) >> (32 - Self::BITS)) as usize;
        loop {
            let entry = &mut self.0[index % Self::LEN];
            if *entry >> MAX_BITS == key {
                return Some(*entry & (MAX_CODES as u32 - 1));
            }
            if *entry == Self::EMPTY {
                *entry = key << MAX_BITS | new;
                return None;
            }
            // There are twice as many entries as there are codes, so there always is an empty one
            index += 1;
        }
    }
}

multiversion! {
/// Encodes indices, which must all be less than `1 << min_code_size`.
pub fn encode(data: &[u8], min_code_size: u8) -> Vec<u8> {
    let clear = 1_u32 << min_code_size;
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    let mut buffer = 0_u64;
    let mut len = 0;
    let mut write = |code: u32, bits: u32| {
        buffer |= (code as u64) << len;
        len += bits;
        if len >= 32 {
            out.extend_from_slice(&(buffer as u32).to_le_bytes());
            buffer >>= 32;
            len -= 32;
        }
    };

    let mut codes = Codes([Codes::EMPTY; Codes::LEN]);
    let mut bits = min_code_size as u32 + 1;
    let mut next = clear + 2;
    write(clear, bits);
    if let Some((&first, rest)) = data.split_first() {
        let mut current = first as u32;
        for &byte in rest {
            if let Some(code) = codes.find_or_insert(current, byte, next) {
                current = code;
                continue;
            }
            write(current, bits);
            current = byte as u32;
            // The decoder always is one entry behind, so codes only become longer after the next one
            if next == 1 << bits {
                bits += 1;
            }
            next += 1;
            if next == MAX_CODES as u32 {
                write(clear, bits);
                codes.0.fill(Codes::EMPTY);
                bits = min_code_size as u32 + 1;
                next = clear + 2;
            }
        }
        write(current, bits);
        if next == 1 << bits && bits < MAX_BITS {
            bits += 1;
        }
    }
    write(clear + 1, bits);

    let _ = write;
    out.extend_from_slice(&buffer.to_le_bytes()[..len.div_ceil(8) as usize]);
    out
}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_end_code() {
        let mut state = 1_u32;
        for bits in 2..=8 {
            // The end code can have a different length than what comes before it, so try many of them
            for len in (0..700).chain((4000..4200).step_by(3)).chain([50_000]) {
                let data = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (state >> (32 - bits)) as u8
                    })
                    .collect::<Vec<_>>();
                let encoded = encode(&data, bits as u8);
                assert!(decode(encoded.clone(), bits as u8, len).unwrap() == data);
                let result = decode(encoded, bits as u8, len + 1);
                assert_eq!(result, Err("too few pixels"));
            }
        }
    }
}
