use super::{dct::forward, ZIGZAG};
use crate::codec::simd::{deinterleave, deinterleave_4, nonzero_mask, Bytes8, Ints};

/// The layout of the pixels that are encoded.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Luma,
    Rgb,
    /// The last channel is ignored.
    Rgba,
}

impl Layout {
    const fn channels(self) -> usize {
        match self {
            Self::Luma => 1,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

// These are the tables suggested by the specification
const LUMA_FACTORS: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56,
    14, 17, 22, 29, 51, 87, 80, 62, 18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113,
    92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];
const CHROMA_FACTORS: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];
const DC_SYMBOLS: [u8; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const LUMA_DC_COUNTS: [u8; 16] = [
    0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const CHROMA_DC_COUNTS: [u8; 16] = [
    0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const LUMA_AC_COUNTS: [u8; 16] = [
    0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D,
];
const CHROMA_AC_COUNTS: [u8; 16] = [
    0x00, 0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02, 0x77,
];
const LUMA_AC_SYMBOLS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
    0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
    0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
    0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
    0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
    0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
    0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
    0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
    0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];
const CHROMA_AC_SYMBOLS: [u8; 162] = [
    0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
    0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
    0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
    0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
    0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
    0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
    0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
    0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
    0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
    0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

/// The code of every symbol, with the length in the lowest 8 bits.
struct Codes([u32; 256]);

impl Codes {
    const fn new(counts: &[u8; 16], symbols: &[u8]) -> Self {
        let mut codes = [0; 256];
        let (mut code, mut index, mut length) = (0, 0, 1);
        while length <= 16 {
            let mut i = 0;
            while i < counts[length - 1] {
                codes[symbols[index] as usize] = code << 8 | length as u32;
                code += 1;
                index += 1;
                i += 1;
            }
            code <<= 1;
            length += 1;
        }
        Self(codes)
    }
}

static LUMA_DC: Codes = Codes::new(&LUMA_DC_COUNTS, &DC_SYMBOLS);
static CHROMA_DC: Codes = Codes::new(&CHROMA_DC_COUNTS, &DC_SYMBOLS);
static LUMA_AC: Codes = Codes::new(&LUMA_AC_COUNTS, &LUMA_AC_SYMBOLS);
static CHROMA_AC: Codes = Codes::new(&CHROMA_AC_COUNTS, &CHROMA_AC_SYMBOLS);

/// Writes bits starting from the most significant one.
struct ScanWriter {
    out: Vec<u8>,
    /// The lowest bits are the ones that were added last.
    buffer: u64,
    /// How many bits can still be added.
    free: u32,
}

impl ScanWriter {
    #[inline(always)]
    fn write(&mut self, bits: u32, len: u32) {
        if len <= self.free {
            self.buffer = self.buffer << len | bits as u64;
            self.free -= len;
            return;
        }
        // The upper part still fits, and there are no more than 32 bits so this never shifts by too much
        let rest = len - self.free;
        let word = self.buffer << self.free | (bits >> rest) as u64;
        self.flush(word);
        // Whatever was written already is shifted out of the buffer before it is used
        self.buffer = bits as u64;
        self.free = 64 - rest;
    }

    #[inline(always)]
    fn flush(&mut self, word: u64) {
        let has_marker = (!word).wrapping_sub(0x0101_0101_0101_0101) & word & 0x8080_8080_8080_8080;
        if has_marker == 0 {
            self.out.extend_from_slice(&word.to_be_bytes());
        } else {
            self.flush_escaped(word);
        }
    }

    /// Adds a zero after every 0xFF, as that would be the start of a marker otherwise.
    #[cold]
    fn flush_escaped(&mut self, word: u64) {
        for byte in word.to_be_bytes() {
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        // The last byte is filled up with ones
        let missing = self.free % 8;
        self.write((1 << missing) - 1, missing);
        let len = (64 - self.free) / 8;
        for i in (0..len).rev() {
            let byte = (self.buffer >> (i * 8)) as u8;
            self.out.push(byte);
            if byte == 0xFF {
                self.out.push(0);
            }
        }
        self.out
    }
}

/// Divides coefficients without actually having to divide anything.
struct Quantizer {
    /// Half of each divisor, which is needed for rounding.
    halves: [i16; 64],
    /// 2^(16 + n) divided by each divisor, where n is as large as possible for this to still fit.
    reciprocals: [i16; 64],
    /// 2^(16 - n)
    scales: [i16; 64],
}

impl Quantizer {
    fn new(factors: &[u8; 64]) -> Self {
        let mut quantizer = Self {
            halves: [0; 64],
            reciprocals: [0; 64],
            scales: [0; 64],
        };
        for (i, &factor) in factors.iter().enumerate() {
            // The transform results in values that are 8 times too large
            let divisor = factor as u32 * 8;
            let shift = (divisor - 1).ilog2();
            quantizer.halves[i] = (divisor / 2) as i16;
            quantizer.reciprocals[i] = (1_u32 << (16 + shift)).div_ceil(divisor) as i16;
            quantizer.scales[i] = (1 << (16 - shift)) as i16;
        }
        quantizer
    }

    #[inline(always)]
    fn quantize(&self, rows: [Ints; 8]) -> [Ints; 8] {
        let load = |values: &[i16; 64], y: usize| Ints::new(values[y * 8..].first_chunk().unwrap());
        std::array::from_fn(|y| {
            let row = rows[y];
            let value = row.abs().add(load(&self.halves, y));
            let value = value
                .mul_high_unsigned(load(&self.reciprocals, y))
                .mul_high_unsigned(load(&self.scales, y));
            value.copy_sign(row)
        })
    }
}

fn scale_factors(factors: &[u8; 64], quality: u8) -> [u8; 64] {
    let quality = quality.clamp(1, 100) as u32;
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - quality * 2
    };
    factors.map(|factor| ((factor as u32 * scale + 50) / 100).clamp(1, 255) as u8)
}

/// One of the channels of the image.
struct Plane {
    /// The amount of blocks in each direction for every group.
    size: usize,
    stride: usize,
    /// The pixels of a row of groups.
    pixels: Vec<u8>,
    quantizer: Quantizer,
    dc: &'static Codes,
    ac: &'static Codes,
    previous_dc: i32,
}

/// Encodes pixels as a JPEG, and adds it to the output.
pub fn encode_jpeg(
    (width, height): (u16, u16),
    layout: Layout,
    data: &[u8],
    quality: u8,
    out: Vec<u8>,
) -> Vec<u8> {
    let luma_factors = scale_factors(&LUMA_FACTORS, quality);
    let chroma_factors = scale_factors(&CHROMA_FACTORS, quality);
    // Colors are stored in half of the resolution, which is hard to notice except for in high qualities
    let size = if layout == Layout::Luma || quality >= 90 {
        1
    } else {
        2
    };
    let mut out = out;
    out.reserve(data.len() / 8 + 1024);
    out.extend_from_slice(&[0xFF, 0xD8]);
    write_headers(
        &mut out,
        (width, height),
        layout,
        size,
        [&luma_factors, &chroma_factors],
    );

    let (width, height) = (width as usize, height as usize);
    let groups_per_row = width.div_ceil(size * 8);
    let create_plane = |size: usize, factors, dc, ac| Plane {
        size,
        stride: groups_per_row * size * 8,
        pixels: vec![0; groups_per_row * size * size * 64],
        quantizer: Quantizer::new(factors),
        dc,
        ac,
        previous_dc: 0,
    };
    let mut planes = vec![create_plane(size, &luma_factors, &LUMA_DC, &LUMA_AC)];
    if layout != Layout::Luma {
        for _ in 0..2 {
            planes.push(create_plane(1, &chroma_factors, &CHROMA_DC, &CHROMA_AC));
        }
    }

    let mut writer = ScanWriter {
        out,
        buffer: 0,
        free: 64,
    };
    let row_len = width * layout.channels();
    let group_len = size * 8;
    // The full resolution of the colors, if they are stored in half of it
    let full_stride = groups_per_row * group_len;
    let mut full = [(); 2].map(|()| {
        vec![
            0;
            if size == 2 {
                full_stride * group_len
            } else {
                0
            }
        ]
    });
    for start in (0..height).step_by(group_len) {
        for y in 0..group_len {
            // The last row is repeated to fill up blocks
            let source_y = (start + y).min(height - 1);
            let source = &data[source_y * row_len..][..row_len];
            let range = y * full_stride..(y + 1) * full_stride;
            match &mut planes[..] {
                [luma, cb, cr] => {
                    let luma = &mut luma.pixels[range.clone()];
                    let (cb, cr) = if size == 2 {
                        let [cb, cr] = &mut full;
                        (&mut cb[range.clone()], &mut cr[range])
                    } else {
                        (&mut cb.pixels[range.clone()], &mut cr.pixels[range])
                    };
                    if layout == Layout::Rgba {
                        split_row::<4>(source, luma, cb, cr);
                    } else {
                        split_row::<3>(source, luma, cb, cr);
                    }
                }
                planes => {
                    let target = &mut planes[0].pixels[range];
                    target[..width].copy_from_slice(source);
                    target[width..].fill(source[width - 1]);
                }
            }
        }
        if size == 2 {
            for (plane, full) in planes[1..].iter_mut().zip(&full) {
                halve(full, full_stride, &mut plane.pixels);
            }
        }

        for x in 0..groups_per_row {
            for plane in &mut planes {
                for block_y in 0..plane.size {
                    for block_x in 0..plane.size {
                        let start = block_y * 8 * plane.stride + (x * plane.size + block_x) * 8;
                        let pixels = &plane.pixels[start..start + plane.stride * 7 + 8];
                        let rows = std::array::from_fn(|y| {
                            Bytes8::new(*pixels[y * plane.stride..].first_chunk().unwrap())
                        });
                        let rows = plane.quantizer.quantize(forward(rows));
                        write_block(
                            &mut writer,
                            rows,
                            plane.dc,
                            plane.ac,
                            &mut plane.previous_dc,
                        );
                    }
                }
            }
        }
    }

    let mut out = writer.finish();
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

fn write_headers(
    out: &mut Vec<u8>,
    (width, height): (u16, u16),
    layout: Layout,
    size: usize,
    factors: [&[u8; 64]; 2],
) {
    let count = if layout == Layout::Luma { 1 } else { 3 };
    let mut write = |marker: u8, parts: &[&[u8]]| {
        let len = parts.iter().map(|part| part.len()).sum::<usize>() + 2;
        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&(len as u16).to_be_bytes());
        for part in parts {
            out.extend_from_slice(part);
        }
    };
    write(0xE0, &[b"JFIF\0", &[1, 2, 0, 0, 1, 0, 1, 0, 0]]);

    let tables = if count == 1 { 1 } else { 2 };
    for (i, factors) in factors[..tables].iter().enumerate() {
        write(
            0xDB,
            &[&[i as u8], &ZIGZAG.map(|index| factors[index as usize])],
        );
    }

    let ([h0, h1], [w0, w1]) = (height.to_be_bytes(), width.to_be_bytes());
    let sampling = (size << 4 | size) as u8;
    let components = [1, sampling, 0, 2, 0x11, 1, 3, 0x11, 1];
    let components = &components[..count * 3];
    write(0xC0, &[&[8, h0, h1, w0, w1, count as u8], components]);

    write(0xC4, &[&[0x00], &LUMA_DC_COUNTS, &DC_SYMBOLS]);
    write(0xC4, &[&[0x10], &LUMA_AC_COUNTS, &LUMA_AC_SYMBOLS]);
    if count > 1 {
        write(0xC4, &[&[0x01], &CHROMA_DC_COUNTS, &DC_SYMBOLS]);
        write(0xC4, &[&[0x11], &CHROMA_AC_COUNTS, &CHROMA_AC_SYMBOLS]);
    }
    let components = [1, 0x00, 2, 0x11, 3, 0x11];
    write(
        0xDA,
        &[&[count as u8], &components[..count * 2], &[0, 63, 0]],
    );
}

/// Converts a row to YCbCr, and repeats the last pixel until all of the space is used.
fn split_row<const N: usize>(source: &[u8], luma: &mut [u8], cb: &mut [u8], cr: &mut [u8]) {
    let targets = luma
        .chunks_exact_mut(8)
        .zip(cb.chunks_exact_mut(8))
        .zip(cr.chunks_exact_mut(8));
    let mut chunks = source.chunks(8 * N);
    for ((luma, cb), cr) in targets {
        // There is always at least one pixel, as this is never more than what is needed to fill up a group
        let chunk = chunks.next().unwrap_or_else(|| &source[source.len() - N..]);
        let mut padded = [0; 32];
        let pixels = if chunk.len() == 8 * N {
            chunk
        } else {
            for (i, pixel) in padded[..8 * N].chunks_exact_mut(N).enumerate() {
                let start = i.min(chunk.len() / N - 1) * N;
                pixel.copy_from_slice(&chunk[start..start + N]);
            }
            &padded[..8 * N]
        };
        let channels = if N == 3 {
            deinterleave(pixels.try_into().unwrap())
        } else {
            deinterleave_4(pixels.try_into().unwrap())
        };
        let converted = to_ycc(channels);
        for (target, values) in [luma, cb, cr].into_iter().zip(converted) {
            target.copy_from_slice(&values.to_array());
        }
    }
}

#[inline(always)]
fn to_ycc(channels: [Bytes8; 3]) -> [Bytes8; 3] {
    /// The results are multiplied by this, which is needed to round them.
    const BITS: i32 = 6;
    const fn factor(value: f64) -> i16 {
        (value * (1 << (BITS + 8)) as f64 + 0.5) as i16
    }

    let [r, g, b] = channels.map(|channel| Ints::from_bytes(channel).shift_left::<7>());
    // Multiplying always rounds down, so add slightly more than a half
    let half = Ints::splat((1 << (BITS - 1)) + 1);
    let middle = half.add(Ints::splat(128 << BITS));

    let luma = r
        .mul_high(const { factor(0.299) })
        .add(g.mul_high(const { factor(0.587) }))
        .add(b.mul_high(const { factor(0.114) }))
        .add(half);
    // The largest factor is 0.5, which is the same as shifting
    let cb = middle
        .add(b.shift_right::<{ 8 - BITS }>())
        .sub(r.mul_high(const { factor(0.168_736) }))
        .sub(g.mul_high(const { factor(0.331_264) }));
    let cr = middle
        .add(r.shift_right::<{ 8 - BITS }>())
        .sub(g.mul_high(const { factor(0.418_688) }))
        .sub(b.mul_high(const { factor(0.081_312) }));
    [luma, cb, cr].map(|value| value.shift_right::<BITS>().to_bytes())
}

/// Scales pixels down to half of the resolution.
fn halve(source: &[u8], stride: usize, out: &mut [u8]) {
    let rows = source.chunks_exact(stride * 2);
    for (rows, out) in rows.zip(out.chunks_exact_mut(stride / 2)) {
        let (top, bottom) = rows.split_at(stride);
        let pairs = top.chunks_exact(2).zip(bottom.chunks_exact(2));
        for (out, (top, bottom)) in out.iter_mut().zip(pairs) {
            let sum = top[0] as u16 + top[1] as u16 + bottom[0] as u16 + bottom[1] as u16;
            *out = ((sum + 2) >> 2) as u8;
        }
    }
}

#[inline(always)]
fn write_block(
    writer: &mut ScanWriter,
    rows: [Ints; 8],
    dc: &Codes,
    ac: &Codes,
    previous: &mut i32,
) {
    /// The inverse of [`ZIGZAG`].
    const ORDER: [u8; 64] = {
        let mut order = [0; 64];
        let mut i = 0;
        while i < 64 {
            order[ZIGZAG[i] as usize] = i as u8;
            i += 1;
        }
        order
    };

    /// Values are stored with as few bits as possible, where negative ones start with a 0.
    #[inline(always)]
    fn write(writer: &mut ScanWriter, codes: &Codes, run: u32, value: i32) {
        let size = 32 - value.unsigned_abs().leading_zeros();
        let bits = (value + (value >> 31)) as u32 & ((1 << size) - 1);
        let code = codes.0[((run << 4 | size) & 255) as usize];
        writer.write(code >> 8 << size | bits, (code & 255) + size);
    }

    // Most coefficients are usually zero, so only the other ones are looked at
    let mut remaining = nonzero_mask(&rows) & !1;
    let values = rows.map(Ints::to_array);
    let value = values[0][0] as i32;
    write(writer, dc, 0, value - *previous);
    *previous = value;

    let mut ordered = 0_u64;
    while remaining != 0 {
        ordered |= 1 << ORDER[remaining.trailing_zeros() as usize & 63];
        remaining &= remaining - 1;
    }
    let mut last = 0;
    while ordered != 0 {
        let position = ordered.trailing_zeros();
        let mut run = position - last - 1;
        while run > 15 {
            let code = ac.0[0xF0];
            writer.write(code >> 8, code & 255);
            run -= 16;
        }
        let index = ZIGZAG[position as usize & 63] as usize;
        write(writer, ac, run, values[index / 8][index % 8] as i32);
        last = position;
        ordered &= ordered - 1;
    }
    if last < 63 {
        let code = ac.0[0];
        writer.write(code >> 8, code & 255);
    }
}
