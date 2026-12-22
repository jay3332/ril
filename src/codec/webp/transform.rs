//! Undoes the transforms that make lossless images easier to compress.

use super::lossless::Rgba;
use crate::codec::simd::Bytes8;

pub enum Transform {
    /// Only the difference to a prediction is stored.
    Predict {
        bits: u32,
        blocks_per_row: usize,
        modes: Vec<u8>,
        /// The row above the current one, with one more pixel at the end.
        above: Vec<Rgba>,
        current: Vec<Rgba>,
    },
    /// Red and blue were changed by an amount that depends on the other channels.
    Color {
        bits: u32,
        blocks_per_row: usize,
        blocks: Vec<Rgba>,
    },
    /// The green value was subtracted from red and blue.
    AddGreen,
    /// Pixels are indices into a palette. There are `1 << bits` of them in each pixel that was stored.
    Palette {
        bits: u32,
        /// All pixels that each value stands for.
        colors: Vec<Rgba>,
        width: usize,
    },
}

impl Transform {
    pub fn predict(bits: u32, blocks_per_row: usize, blocks: &[Rgba], width: usize) -> Self {
        Self::Predict {
            bits,
            blocks_per_row,
            modes: blocks.iter().map(|block| block[1] & 15).collect(),
            above: vec![[0; 4]; width + 1],
            current: vec![[0; 4]; width + 1],
        }
    }

    /// The palette always has to have 256 colors.
    pub fn palette(bits: u32, palette: &[Rgba], width: usize) -> Self {
        let index_bits = 8 >> bits;
        let mask = (1 << index_bits) - 1;
        let colors = (0..256).flat_map(|value| {
            (0..1 << bits).map(move |x| palette[value >> (x * index_bits) & mask])
        });
        Self::Palette {
            bits,
            colors: colors.collect(),
            width,
        }
    }

    /// Undoes this for a single row. Rows have to be passed in the order they appear in.
    pub fn undo(&mut self, row: &mut [Rgba], y: usize) {
        match self {
            Self::AddGreen => {
                for pixel in row {
                    let color = u32::from_le_bytes(*pixel);
                    let green = (color >> 8 & 0xFF) * 0x0001_0001;
                    let red_blue = (color & 0x00FF_00FF).wrapping_add(green) & 0x00FF_00FF;
                    *pixel = (color & 0xFF00_FF00 | red_blue).to_le_bytes();
                }
            }
            Self::Color {
                bits,
                blocks_per_row,
                blocks,
            } => {
                let blocks = &blocks[(y >> *bits) * *blocks_per_row..][..*blocks_per_row];
                // A palette would have to be undone before this if there was one, which makes rows wider
                for (pixels, &[r_to_b, g_to_b, g_to_r, _]) in row.chunks_mut(1 << *bits).zip(blocks)
                {
                    add_color(
                        pixels,
                        [g_to_r, g_to_b, r_to_b].map(|value| value as i8 as i32),
                    );
                }
            }
            Self::Palette {
                bits,
                colors,
                width,
            } => {
                let row = &mut row[..*width];
                match bits {
                    0 => expand::<1>(row, colors),
                    1 => expand::<2>(row, colors),
                    2 => expand::<4>(row, colors),
                    _ => expand::<8>(row, colors),
                }
            }
            Self::Predict {
                bits,
                blocks_per_row,
                modes,
                above,
                current,
            } => {
                let width = above.len() - 1;
                let row = &mut row[..width];
                if y == 0 {
                    row[0][3] = row[0][3].wrapping_add(255);
                    add_left(row, 1, width);
                    above[..width].copy_from_slice(row);
                    return;
                }

                // The pixel to the upper right of the last one is the first one of this row
                row[0] = (Pixel::new(row[0]).add(Pixel::new(above[0]))).get();
                above[width] = row[0];
                let modes = &modes[(y >> *bits) * *blocks_per_row..][..*blocks_per_row];
                let mut start = 1;
                let mut index = 0;
                while start < width {
                    let mode = modes[index];
                    while index < modes.len() && modes[index] == mode {
                        index += 1;
                    }
                    let end = (index << *bits).min(width);
                    if start < end {
                        add_prediction(mode, row, above, start, end);
                    }
                    start = start.max(end);
                }
                current[..width].copy_from_slice(row);
                std::mem::swap(above, current);
            }
        }
    }
}

/// Replaces every value at the start of the row by the pixels it stands for.
fn expand<const COUNT: usize>(row: &mut [Rgba], colors: &[Rgba]) {
    let get = |value: Rgba| -> &[Rgba; COUNT] {
        let start = value[1] as usize * COUNT;
        colors[start..].first_chunk().unwrap()
    };
    // Going backwards makes sure that nothing is overwritten before it is used
    let count = row.len() / COUNT;
    let rest = row.len() % COUNT;
    if rest > 0 {
        let pixels = get(row[count]);
        row[count * COUNT..].copy_from_slice(&pixels[..rest]);
    }
    for i in (0..count).rev() {
        let pixels = get(row[i]);
        row[i * COUNT..][..COUNT].copy_from_slice(pixels);
    }
}

/// Adds a part of other channels to red and blue.
fn add_color(pixels: &mut [Rgba], [g_to_r, g_to_b, r_to_b]: [i32; 3]) {
    // Doing this all with integers that have the size of a pixel makes it a lot easier to vectorize
    for pixel in pixels {
        let color = u32::from_le_bytes(*pixel);
        let green = (color << 16) as i32 >> 24;
        let red = (color & 0xFF).wrapping_add((g_to_r * green >> 5) as u32) & 0xFF;
        let signed_red = (red << 24) as i32 >> 24;
        let blue = (color >> 16)
            .wrapping_add((g_to_b * green >> 5) as u32)
            .wrapping_add((r_to_b * signed_red >> 5) as u32)
            & 0xFF;
        *pixel = (color & 0xFF00_FF00 | red | blue << 16).to_le_bytes();
    }
}

/// A single pixel in a SIMD register, as that is where all of them are processed.
#[derive(Copy, Clone)]
struct Pixel(Bytes8);

impl Pixel {
    #[inline(always)]
    fn new(pixel: Rgba) -> Self {
        Self(Bytes8::from_pixel(pixel))
    }

    #[inline(always)]
    fn get(self) -> Rgba {
        self.0.to_pixel()
    }

    #[inline(always)]
    fn add(self, other: Self) -> Self {
        Self(self.0.add(other.0))
    }

    #[inline(always)]
    fn average(self, other: Self) -> Self {
        Self(self.0.average(other.0))
    }

    /// Returns `self + a - b`, limited to what fits into a byte.
    #[inline(always)]
    fn add_difference(self, a: Self, b: Self) -> Self {
        // One of these is always zero for each channel
        let (positive, negative) = (a.0.saturating_sub(b.0), b.0.saturating_sub(a.0));
        Self(self.0.saturating_add(positive).saturating_sub(negative))
    }

    /// Returns `self + (self - other) / 2`, limited to what fits into a byte.
    #[inline(always)]
    fn add_half_difference(self, other: Self) -> Self {
        let positive = self.0.saturating_sub(other.0).halve();
        let negative = other.0.saturating_sub(self.0).halve();
        Self(self.0.saturating_add(positive).saturating_sub(negative))
    }
}

/// Adds the pixel to the left to each pixel.
fn add_left(row: &mut [Rgba], start: usize, end: usize) {
    let mut left = Pixel::new(row[start - 1]);
    for pixel in &mut row[start..end] {
        left = left.add(Pixel::new(*pixel));
        *pixel = left.get();
    }
}

/// Adds predictions to pixels that all use the same mode. This never includes the first pixel of a row.
fn add_prediction(mode: u8, row: &mut [Rgba], above: &[Rgba], start: usize, end: usize) {
    // These only depend on the row above, so all of them can be processed at the same time
    let add_above = |row: &mut [Rgba], offset: usize| {
        let above = &above[start + offset - 1..end + offset - 1];
        for (pixel, above) in row[start..end].iter_mut().zip(above) {
            *pixel = add_bytes(*pixel, *above);
        }
    };
    let add_average = |row: &mut [Rgba], offset: usize| {
        let first = &above[start + offset - 1..end + offset - 1];
        let second = &above[start + offset..end + offset];
        for ((pixel, a), b) in row[start..end].iter_mut().zip(first).zip(second) {
            let (a, b) = (u32::from_le_bytes(*a), u32::from_le_bytes(*b));
            let average = (a & b) + ((a ^ b) >> 1 & 0x7F7F_7F7F);
            *pixel = add_bytes(*pixel, average.to_le_bytes());
        }
    };
    /// Handles modes for which the prediction depends on the previous pixel.
    #[inline(always)]
    fn add_each(
        row: &mut [Rgba],
        above: &[Rgba],
        (start, end): (usize, usize),
        // Receives the pixels to the left, upper left, above and upper right
        predict: impl Fn(Pixel, Pixel, Pixel, Pixel) -> Pixel,
    ) {
        let mut left = Pixel::new(row[start - 1]);
        let above = above[start - 1..=end].windows(3);
        for (pixel, above) in row[start..end].iter_mut().zip(above) {
            let [top_left, top, top_right] = [above[0], above[1], above[2]].map(Pixel::new);
            left = predict(left, top_left, top, top_right).add(Pixel::new(*pixel));
            *pixel = left.get();
        }
    }

    let range = (start, end);
    match mode {
        1 => add_left(row, start, end),
        2 => add_above(row, 1),
        3 => add_above(row, 2),
        4 => add_above(row, 0),
        5 => add_each(row, above, range, |l, _, t, tr| l.average(tr).average(t)),
        6 => add_each(row, above, range, |l, tl, _, _| l.average(tl)),
        7 => add_each(row, above, range, |l, _, t, _| l.average(t)),
        8 => add_average(row, 0),
        9 => add_average(row, 1),
        10 => add_each(row, above, range, |l, tl, t, tr| {
            l.average(tl).average(t.average(tr))
        }),
        11 => add_each(row, above, range, |l, tl, t, _| {
            Pixel(Bytes8::select_pixel(l.0, t.0, tl.0))
        }),
        12 => add_each(row, above, range, |l, tl, t, _| l.add_difference(t, tl)),
        13 => add_each(row, above, range, |l, tl, t, _| {
            l.average(t).add_half_difference(tl)
        }),
        // Everything else is predicted to be black
        _ => {
            for pixel in &mut row[start..end] {
                pixel[3] = pixel[3].wrapping_add(255);
            }
        }
    }
}

#[inline(always)]
const fn add_bytes(a: Rgba, b: Rgba) -> Rgba {
    let (a, b) = (u32::from_le_bytes(a), u32::from_le_bytes(b));
    // Leave out the highest bit of each byte, so that there is no carry to the next one
    let sum = (a & 0x7F7F_7F7F) + (b & 0x7F7F_7F7F);
    (sum ^ (a ^ b) & 0x8080_8080).to_le_bytes()
}
