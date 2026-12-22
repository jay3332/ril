//! Encodes images as fast as possible.
//!
//! The same prediction is used everywhere, the only matches are repetitions of the previous pixel, and codes
//! are based on a small part of the image. This means that most rows only have to be looked at once.

use super::{
    codes::write_code,
    histogram::{
        code_ranges, entropy, split_value, Histogram, ALPHA, BLUE, CACHE, DISTANCE, GREEN, LENGTH,
        RED,
    },
    matches::{Token, MAX_LEN},
    subtract, subtract_green,
    transform::{subtract_prediction, BLACK},
    Rgba,
};
use crate::codec::bits::BitWriter;
use std::ops::Range;

/// Shorter repetitions are stored as separate pixels.
const MIN_LEN: usize = 4;
/// What is stored for the distance to the previous pixel.
const PREVIOUS: u32 = 2;
/// The transforms are stored for blocks of this size, as the exponent of a power of two.
const BLOCK_BITS: u32 = 9;

/// The predictions to choose from, where 0 is the same as not having any.
const MODES: [u8; 5] = [0, 1, 2, 7, 12];

/// An image where pixels have 3 or 4 channels.
#[derive(Copy, Clone)]
pub struct Image<'a> {
    pub data: &'a [u8],
    pub channels: usize,
    pub width: usize,
}

impl Image<'_> {
    const fn height(&self) -> usize {
        self.data.len() / self.channels / self.width
    }

    #[inline(always)]
    fn load(&self, y: usize, out: &mut [Rgba], convert: impl Fn(Rgba) -> Rgba) {
        let len = self.width * self.channels;
        let row = &self.data[y * len..][..len];
        if self.channels == 4 {
            let pixels = row.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]);
            out.iter_mut()
                .zip(pixels)
                .for_each(|(out, pixel)| *out = convert(pixel));
        } else {
            // Reading 4 bytes at once is faster, but the last pixel does not have that many
            for (out, bytes) in out.iter_mut().zip(row.windows(4).step_by(3)) {
                let pixel = u32::from_le_bytes(bytes.try_into().unwrap());
                *out = convert((pixel | 0xFF00_0000).to_le_bytes());
            }
            if let ([.., out], [.., r, g, b]) = (out, row) {
                *out = convert([*r, *g, *b, 255]);
            }
        }
    }
}

/// Finds the differences of pixels to what is predicted for them, one row at a time.
struct Rows<'a> {
    image: Image<'a>,
    has_green: bool,
    /// The row above and the current one.
    buffer: Vec<Rgba>,
    /// Which row the current one is, if there is one already.
    current: Option<usize>,
    out: Vec<Rgba>,
}

impl<'a> Rows<'a> {
    fn new(image: Image<'a>, has_green: bool) -> Self {
        Self {
            image,
            has_green,
            buffer: vec![[0; 4]; image.width * 2],
            current: None,
            out: vec![[0; 4]; image.width],
        }
    }

    /// Loads a row together with the one above.
    fn load(&mut self, y: usize) {
        if self.current == Some(y) {
            return;
        }
        let (above, row) = self.buffer.split_at_mut(self.image.width);
        let copy = |y: usize, out: &mut [Rgba]| {
            if self.has_green {
                self.image.load(y, out, subtract_green);
            } else {
                self.image.load(y, out, |pixel| pixel);
            }
        };
        if y > 0 {
            if self.current == Some(y - 1) {
                above.copy_from_slice(row);
            } else {
                copy(y - 1, above);
            }
        }
        copy(y, row);
        self.current = Some(y);
    }

    fn predict(&mut self, y: usize, mode: u8) -> &[Rgba] {
        self.load(y);
        let (width, buffer) = (self.image.width, &self.buffer[..]);
        if y == 0 {
            self.out[0] = subtract(buffer[width], BLACK);
            subtract_prediction(1, buffer, width + 1, width, &mut self.out[1..]);
        } else {
            self.out[0] = subtract(buffer[width], buffer[0]);
            subtract_prediction(mode, buffer, width + 1, width, &mut self.out[1..]);
        }
        &self.out
    }
}

/// What to do with the parts of an image.
trait Sink {
    fn add_pixels(&mut self, pixels: &[Rgba]);

    /// Repeats the previous pixel.
    fn repeat(&mut self, len: usize);
}

/// Splits rows into pixels and repetitions of the previous one, which can continue in the next row.
struct Splitter {
    previous: Rgba,
    /// How often the previous pixel was repeated so far.
    run: usize,
}

impl Splitter {
    const fn new(first: Rgba) -> Self {
        // The first pixel never is a repetition
        Self {
            previous: [!first[0], 0, 0, 0],
            run: 0,
        }
    }

    #[inline(always)]
    fn add(&mut self, mut row: &[Rgba], sink: &mut impl Sink) {
        loop {
            let previous = self.previous;
            let len = row.iter().take_while(|&&pixel| pixel == previous).count();
            self.run += len;
            row = &row[len..];
            if row.is_empty() {
                return;
            }
            self.finish(sink);

            let repeated = row.windows(MIN_LEN + 1).position(|pixels| {
                pixels[0] == pixels[1] && pixels[1..].iter().all(|&pixel| pixel == pixels[0])
            });
            // Shorter repetitions at the end could continue in the next row, but that does not make a
            // difference
            let (pixels, rest) = row.split_at(repeated.map_or(row.len(), |start| start + 1));
            sink.add_pixels(pixels);
            self.previous = pixels[pixels.len() - 1];
            row = rest;
        }
    }

    /// Adds repetitions that are not a part of anything yet.
    #[inline(always)]
    fn finish(&mut self, sink: &mut impl Sink) {
        while self.run >= MIN_LEN {
            let len = self.run.min(MAX_LEN);
            sink.repeat(len);
            self.run -= len;
        }
        sink.add_pixels(&[self.previous; MIN_LEN][..self.run]);
        self.run = 0;
    }
}

impl Sink for Histogram {
    #[inline(always)]
    fn add_pixels(&mut self, pixels: &[Rgba]) {
        for &pixel in pixels {
            self.add(Token::Literal, pixel);
        }
    }

    fn repeat(&mut self, len: usize) {
        let (len, distance) = (len as u16, PREVIOUS);
        self.add(Token::Copy { len, distance }, BLACK);
    }
}

struct Writer<'a> {
    bits: BitWriter,
    codes: &'a [u32; CACHE],
    has_alpha: bool,
}

#[inline(always)]
fn get_code(codes: &[u32; CACHE], index: usize) -> (u64, u32) {
    (u64::from(codes[index] & 0xFFFF), codes[index] >> 16)
}

impl Sink for Writer<'_> {
    #[inline(always)]
    fn add_pixels(&mut self, pixels: &[Rgba]) {
        let get = |index: usize| get_code(self.codes, index);
        let get_color = |[r, g, b, _]: Rgba| {
            let (g, g_len) = get(GREEN + g as usize);
            let (r, r_len) = get(RED + r as usize);
            let (b, b_len) = get(BLUE + b as usize);
            let len = g_len + r_len;
            (g | r << g_len | b << len, len + b_len)
        };
        if self.has_alpha {
            self.bits.write_all(pixels.iter(), |&pixel| {
                let (color, len) = get_color(pixel);
                let (alpha, alpha_len) = get(ALPHA + pixel[3] as usize);
                (color | alpha << len, len + alpha_len)
            });
        } else {
            self.bits
                .write_all(pixels.iter(), |&pixel| get_color(pixel));
        }
    }

    fn repeat(&mut self, len: usize) {
        // The distance is always the same, so its code has no bits
        let (symbol, extra, extra_bits) = split_value(len as u32);
        let (code, len) = get_code(self.codes, LENGTH + symbol);
        self.bits
            .write(code | u64::from(extra) << len, len + extra_bits);
    }
}

/// Finds the transforms that result in the smallest differences for a few rows.
fn find_transforms(image: Image<'_>) -> (bool, u8) {
    /// How many rows to look at.
    const SAMPLES: usize = 12;

    let height = image.height();
    let step = height.div_ceil(SAMPLES);
    let mut best = (f32::MAX, (false, 0));
    for has_green in [true, false] {
        let mut rows = Rows::new(image, has_green);
        let mut counts = [[[0; 256]; 4]; MODES.len()];
        for y in (step / 2..height).step_by(step) {
            for (&mode, counts) in MODES.iter().zip(&mut counts) {
                let mut previous = BLACK;
                for &pixel in rows.predict(y, mode) {
                    // Repetitions almost do not need any space
                    if pixel != previous {
                        for (counts, value) in counts.iter_mut().zip(pixel) {
                            counts[value as usize] += 1;
                        }
                    }
                    previous = pixel;
                }
            }
        }
        for (mode, counts) in MODES.into_iter().zip(&counts) {
            let cost = counts.iter().map(|counts| entropy(counts)).sum::<f32>();
            if cost < best.0 {
                best = (cost, (has_green, mode));
            }
        }
    }
    best.1
}

/// Writes an image without its header.
pub fn write(mut writer: BitWriter, image: Image<'_>) -> Vec<u8> {
    /// Smaller images have codes that are based on all pixels.
    const MIN_SAMPLED: usize = 1 << 16;

    let height = image.height();
    let (has_green, mode) = find_transforms(image);
    if has_green {
        writer.write(1 | 2 << 1, 3);
    }
    writer.write(1 | u64::from(BLOCK_BITS - 2) << 3, 6);
    // This is an image where all pixels are the same, so these do not need any space
    writer.write(0, 1);
    write_codes(&mut writer, &{
        let mut histogram = Histogram::new(0);
        histogram.add(Token::Literal, [0, mode, 0, 255]);
        histogram
    });
    // There are no more transforms, no color cache, and only one group
    writer.write(0, 3);

    let mut rows = Rows::new(image, has_green);
    let mut histogram = Histogram::new(0);
    let step = if image.width * height < MIN_SAMPLED {
        1
    } else {
        8
    };
    let mut splitter = Splitter::new(rows.predict(0, mode)[0]);
    for y in (0..height).step_by(step) {
        splitter.add(rows.predict(y, mode), &mut histogram);
    }
    splitter.finish(&mut histogram);
    let counts = &mut histogram.counts;
    if step > 1 {
        // Anything could be in the rows that were not looked at
        let mut ranges = vec![GREEN..GREEN + 256, LENGTH..CACHE];
        // Channels that are the same everywhere do not need any space, so it is worth it to look for them.
        // This includes grayscale images. The difference is always 0 for these.
        let starts = [RED, BLUE, ALPHA].map(|start| start..start + 256);
        let is_zero = |range: Range<usize>| counts[range][1..].iter().all(|&count| count == 0);
        let mut is_zero = starts.clone().map(is_zero);
        for y in (0..height).filter(|y| y % step != 0) {
            if is_zero == [false; 3] {
                break;
            }
            let combine = |any: u32, &pixel: &Rgba| any | u32::from_le_bytes(pixel);
            let any = rows.predict(y, mode).iter().fold(0, combine);
            let [r, _, b, a] = any.to_le_bytes();
            for (is_zero, any) in is_zero.iter_mut().zip([r, b, a]) {
                *is_zero &= any == 0;
            }
        }
        let starts = starts.into_iter().zip(is_zero);
        ranges.extend(
            starts
                .filter(|(_, is_zero)| !is_zero)
                .map(|(range, _)| range),
        );
        for range in ranges {
            for count in &mut counts[range] {
                *count = *count * step as u32 + 1;
            }
        }
        counts[DISTANCE + split_value(PREVIOUS).0] += 1;
    }

    let codes = write_codes(&mut writer, &histogram);
    let codes = codes.first_chunk().unwrap();
    // Codes for only a single value do not have any bits
    let has_alpha = codes[ALPHA..ALPHA + 256].iter().any(|&code| code > 0);
    let mut writer = Writer {
        bits: writer,
        codes,
        has_alpha,
    };
    let mut splitter = Splitter::new(rows.predict(0, mode)[0]);
    for y in 0..height {
        splitter.add(rows.predict(y, mode), &mut writer);
    }
    splitter.finish(&mut writer);
    writer.bits.finish()
}

fn write_codes(writer: &mut BitWriter, histogram: &Histogram) -> Vec<u32> {
    let mut codes = vec![0; histogram.counts.len()];
    for range in code_ranges(codes.len()) {
        write_code(writer, &histogram.counts[range.clone()], &mut codes[range]);
    }
    codes
}
