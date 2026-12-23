//! Checksums that are used by PNG.

const MODULO: u32 = 65521;

/// Calculates the Adler-32 checksum of the data.
pub fn adler32(adler: u32, data: &[u8]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the feature is available
        return unsafe { adler32_avx2(adler, data) };
    }
    adler32_generic(adler, data)
}

fn adler32_generic(adler: u32, data: &[u8]) -> u32 {
    const LANES: usize = 16;
    /// Few enough bytes for the sum of each lane to fit into 16 bits.
    const BLOCK: usize = 256 * LANES;

    let (mut a, mut b) = (adler & 0xFFFF, adler >> 16);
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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn adler32_avx2(adler: u32, data: &[u8]) -> u32 {
    #[allow(clippy::wildcard_imports)]
    use std::arch::x86_64::*;

    const LANES: usize = 32;
    /// Few enough bytes for all sums to fit into 32 bits.
    const BLOCK: usize = 5552 / LANES * LANES;
    const WEIGHTS: [i8; LANES] = {
        let mut weights = [0; LANES];
        let mut i = 0;
        while i < LANES {
            weights[i] = (LANES - i) as i8;
            i += 1;
        }
        weights
    };

    let add_lanes = |values: __m256i| {
        let mut lanes = [0_u32; 8];
        // SAFETY: this writes exactly 32 bytes
        unsafe { _mm256_storeu_si256(lanes.as_mut_ptr().cast(), values) };
        lanes.iter().sum::<u32>()
    };

    let (mut a, mut b) = (adler & 0xFFFF, adler >> 16);
    let zero = _mm256_setzero_si256();
    let ones = _mm256_set1_epi16(1);
    let weights = _mm256_loadu_si256(WEIGHTS.as_ptr().cast());
    for block in data.chunks(BLOCK) {
        let mut sums = zero;
        let mut sums_of_sums = zero;
        let mut weighted = zero;
        let mut chunks = block.chunks_exact(LANES);
        let len = chunks.len() * LANES;
        for chunk in &mut chunks {
            let chunk = _mm256_loadu_si256(chunk.as_ptr().cast());
            sums_of_sums = _mm256_add_epi32(sums_of_sums, sums);
            sums = _mm256_add_epi32(sums, _mm256_sad_epu8(chunk, zero));
            let pairs = _mm256_maddubs_epi16(chunk, weights);
            weighted = _mm256_add_epi32(weighted, _mm256_madd_epi16(pairs, ones));
        }

        b += a * len as u32 + add_lanes(sums_of_sums) * LANES as u32 + add_lanes(weighted);
        a += add_lanes(sums);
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
    #[cfg(target_arch = "x86_64")]
    if data.len() >= 128 && std::arch::is_x86_feature_detected!("pclmulqdq") {
        // SAFETY: the feature is available
        return unsafe { crc32_x86_64(crc, data) };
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

/// Shifts 64 bytes at a time over the ones that follow, which does not change the checksum of the entire data.
///
/// See "Fast CRC Computation for Generic Polynomials Using PCLMULQDQ Instruction" by Intel.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq")]
unsafe fn crc32_x86_64(crc: u32, data: &[u8]) -> u32 {
    use std::arch::x86_64::{
        __m128i, _mm_clmulepi64_si128, _mm_cvtsi32_si128, _mm_loadu_si128, _mm_set_epi64x,
        _mm_storeu_si128, _mm_xor_si128,
    };

    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    unsafe fn fold(value: __m128i, next: __m128i, by: __m128i) -> __m128i {
        let low = _mm_clmulepi64_si128::<0x00>(value, by);
        let high = _mm_clmulepi64_si128::<0x11>(value, by);
        _mm_xor_si128(_mm_xor_si128(low, high), next)
    }
    let load = |chunk: &[u8]| {
        let chunk: &[u8; 16] = chunk.try_into().unwrap();
        // SAFETY: this reads exactly 16 bytes
        unsafe { _mm_loadu_si128(chunk.as_ptr().cast()) }
    };

    let by_64 = _mm_set_epi64x(0x1_C6E4_1596, 0x1_5444_2BD4);
    let by_16 = _mm_set_epi64x(0x0_CCAA_009E, 0x1_7519_97D0);

    let (first, rest) = data.split_at(64);
    let mut lanes = [0, 16, 32, 48].map(|i| load(&first[i..i + 16]));
    lanes[0] = _mm_xor_si128(lanes[0], _mm_cvtsi32_si128(!crc as i32));
    let mut chunks = rest.chunks_exact(64);
    for chunk in &mut chunks {
        for (i, lane) in lanes.iter_mut().enumerate() {
            *lane = fold(*lane, load(&chunk[i * 16..i * 16 + 16]), by_64);
        }
    }
    let [mut value, second, third, fourth] = lanes;
    for next in [second, third, fourth] {
        value = fold(value, next, by_16);
    }
    let mut chunks = chunks.remainder().chunks_exact(16);
    for chunk in &mut chunks {
        value = fold(value, load(chunk), by_16);
    }

    let mut bytes = [0; 16];
    _mm_storeu_si128(bytes.as_mut_ptr().cast(), value);
    // The initial value is already a part of the bytes, so this has to start from 0
    crc32_tables(crc32_tables(!0, &bytes), chunks.remainder())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_checksums() {
        assert_eq!(adler32(1, b"Wikipedia"), 0x11E6_0398);
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);

        let data = (0..20_000_u32)
            .map(|i| (i * i >> 3) as u8)
            .collect::<Vec<_>>();
        assert_eq!(crc32(0, &data), crc32_tables(0, &data));
        for len in 0..300 {
            let data = &data[len..len * 2];
            assert_eq!(crc32(123, data), crc32_tables(123, data));
        }
        let (mut a, mut b) = (1, 0);
        for &byte in &data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        assert_eq!(adler32(1, &data), b << 16 | a);
        assert_eq!(adler32_generic(1, &data), b << 16 | a);
        assert_eq!(
            adler32(adler32(1, &data[..7000]), &data[7000..]),
            b << 16 | a
        );
        // The largest sums possible
        let ones = [255; 5552 * 2];
        let (mut a, mut b) = (1, 0);
        for &byte in &ones {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        assert_eq!(adler32(1, &ones), b << 16 | a);
        assert_eq!(adler32_generic(1, &ones), b << 16 | a);
    }
}
