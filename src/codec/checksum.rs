//! Checksums that are used by PNG.

/// Calculates the Adler-32 checksum of the data.
pub fn adler32(data: &[u8]) -> u32 {
    const MODULO: u32 = 65521;
    const LANES: usize = 16;
    /// Few enough bytes for the sum of each lane to fit into 16 bits.
    const BLOCK: usize = 256 * LANES;

    let (mut a, mut b) = (1, 0);
    for block in data.chunks(BLOCK) {
        // `a` is the sum of all bytes, and is added to `b` after each one. Every lane has its own sums, which
        // are only combined at the end.
        let mut sums = [0_u16; LANES];
        let mut sums_of_sums = [0_u32; LANES];
        let mut chunks = block.chunks_exact(LANES);
        let len = chunks.len() * LANES;
        for chunk in &mut chunks {
            let chunk: &[u8; LANES] = chunk.try_into().unwrap();
            for i in 0..LANES {
                sums_of_sums[i] += u32::from(sums[i]);
            }
            for i in 0..LANES {
                sums[i] += u16::from(chunk[i]);
            }
        }

        b += a * len as u32 + sums_of_sums.iter().sum::<u32>() % MODULO * LANES as u32;
        for (i, sum) in sums.into_iter().enumerate() {
            a += u32::from(sum);
            b += u32::from(sum) * (LANES - i) as u32;
        }
        for &byte in chunks.remainder() {
            a += u32::from(byte);
            b += a;
        }
        a %= MODULO;
        b %= MODULO;
    }
    b << 16 | a
}

const TABLES: [[u32; 256]; 16] = {
    let mut tables = [[0; 256]; 16];
    let mut i = 0;
    while i < 256 {
        let mut value = i as u32;
        let mut bit = 0;
        while bit < 8 {
            value = value >> 1 ^ (value & 1) * 0xEDB8_8320;
            bit += 1;
        }
        tables[0][i] = value;
        i += 1;
    }
    let mut table = 1;
    while table < 16 {
        let mut i = 0;
        while i < 256 {
            let previous = tables[table - 1][i];
            tables[table][i] = previous >> 8 ^ tables[0][previous as usize & 0xFF];
            i += 1;
        }
        table += 1;
    }
    tables
};

/// Calculates the CRC-32 checksum of the data. `crc` is the checksum of everything before it, or `0`.
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("crc") {
        // SAFETY: the feature is available
        return unsafe { crc32_aarch64(crc, data) };
    }
    crc32_tables(crc, data)
}

fn crc32_tables(crc: u32, data: &[u8]) -> u32 {
    let mut crc = !crc;
    let mut chunks = data.chunks_exact(16);
    for chunk in &mut chunks {
        let mut bytes: [u8; 16] = chunk.try_into().unwrap();
        for (byte, crc) in bytes.iter_mut().zip(crc.to_le_bytes()) {
            *byte ^= crc;
        }
        crc = 0;
        for (i, byte) in bytes.into_iter().enumerate() {
            crc ^= TABLES[15 - i][byte as usize];
        }
    }
    for &byte in chunks.remainder() {
        crc = crc >> 8 ^ TABLES[0][(crc as u8 ^ byte) as usize];
    }
    !crc
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
unsafe fn crc32_aarch64(crc: u32, data: &[u8]) -> u32 {
    use std::arch::aarch64::{__crc32b, __crc32d};

    let mut crc = !crc;
    let mut chunks = data.chunks_exact(8);
    for chunk in &mut chunks {
        crc = __crc32d(crc, u64::from_le_bytes(chunk.try_into().unwrap()));
    }
    for &byte in chunks.remainder() {
        crc = __crc32b(crc, byte);
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_checksums() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);

        let data = (0..20_000_u32)
            .map(|i| (i * i >> 3) as u8)
            .collect::<Vec<_>>();
        assert_eq!(crc32(0, &data), crc32_tables(0, &data));
        let (mut a, mut b) = (1, 0);
        for &byte in &data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        assert_eq!(adler32(&data), b << 16 | a);
        // The largest sums possible
        let ones = [255; 5552 * 2];
        let (mut a, mut b) = (1, 0);
        for &byte in &ones {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        assert_eq!(adler32(&ones), b << 16 | a);
    }
}
