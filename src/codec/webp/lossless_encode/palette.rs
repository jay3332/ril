//! Stores colors as an index into a palette.

use super::{subtract, Rgba};

const SLOTS: usize = 1024;

pub struct Palette {
    colors: Vec<Rgba>,
    /// The colors that are found at each hash, along with their index.
    slots: Box<[Option<(Rgba, u8)>; SLOTS]>,
}

impl Palette {
    /// Returns the location of a color, or of where it would have to be added.
    #[inline(always)]
    fn locate(slots: &[Option<(Rgba, u8)>; SLOTS], color: Rgba) -> usize {
        let hash = u32::from_le_bytes(color).wrapping_mul(0x9E37_79B1) >> 22;
        let mut slot = hash as usize;
        // There are always empty ones, as there are a lot more of them than colors
        while slots[slot].is_some_and(|(other, _)| other != color) {
            slot = (slot + 1) % SLOTS;
        }
        slot
    }

    /// Returns `None` if there are more than 256 colors.
    pub fn new(pixels: &[Rgba]) -> Option<Self> {
        let mut slots = Box::new([None; SLOTS]);
        let mut colors = Vec::new();
        let mut last = None;
        for &pixel in pixels {
            if last == Some(pixel) {
                continue;
            }
            last = Some(pixel);
            let slot = Self::locate(&slots, pixel);
            if slots[slot].is_none() {
                if colors.len() == 256 {
                    return None;
                }
                slots[slot] = Some((pixel, 0));
                colors.push(pixel);
            }
        }

        // Only the differences between colors are stored, so similar ones should be next to each other
        colors.sort_unstable_by_key(|&[r, g, b, a]| u32::from_be_bytes([a, g, r, b]));
        for i in 1..colors.len() {
            let previous = colors[i - 1];
            let closest = (i..colors.len()).min_by_key(|&j| {
                let difference = subtract(colors[j], previous);
                let sizes = difference.map(|value| (value as i8).unsigned_abs() as u32);
                sizes.iter().sum::<u32>()
            });
            colors.swap(i, closest.unwrap_or(i));
        }
        for (i, &color) in colors.iter().enumerate() {
            let slot = Self::locate(&slots, color);
            slots[slot] = Some((color, i as u8));
        }
        Some(Self { colors, slots })
    }

    pub fn len(&self) -> usize {
        self.colors.len()
    }

    #[inline(always)]
    pub fn find(&self, color: Rgba) -> u8 {
        self.slots[Self::locate(&self.slots, color)].map_or(0, |(_, index)| index)
    }

    /// Returns how the palette itself is stored.
    pub fn differences(&self) -> Vec<Rgba> {
        let previous = std::iter::once(&[0; 4]).chain(&self.colors);
        let pairs = self.colors.iter().zip(previous);
        pairs
            .map(|(&color, &other)| subtract(color, other))
            .collect()
    }

    /// Converts an image to indices, multiple of which are stored in a single pixel if there are only a few
    /// colors. Also returns the new width.
    pub fn pack(&self, pixels: &[Rgba], width: usize) -> (Vec<Rgba>, usize) {
        let bits = match self.colors.len() {
            0..=2 => 3,
            3..=4 => 2,
            5..=16 => 1,
            _ => 0,
        };
        let packed_width = width.div_ceil(1 << bits);
        let len = pixels.len() / width * packed_width;
        if self.colors.len() == 1 {
            return (vec![[0, 0, 0, 255]; len], packed_width);
        }
        let mut out = Vec::with_capacity(len);
        let mut last = (self.colors[0], 0);
        for row in pixels.chunks_exact(width) {
            out.extend(row.chunks(1 << bits).map(|chunk| {
                let mut packed = 0;
                for (i, &pixel) in chunk.iter().enumerate() {
                    if pixel != last.0 {
                        last = (pixel, self.find(pixel));
                    }
                    packed |= last.1 << (i * (8 >> bits));
                }
                [0, packed, 0, 255]
            }));
        }
        (out, packed_width)
    }
}
