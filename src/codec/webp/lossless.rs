//! Decodes the lossless variant of WebP.

use super::transform::Transform;
use crate::codec::{
    bits::BitReader,
    huffman::{for_each_code, is_complete},
    simd, DecodeResult,
};

pub const END: &str = "unexpected end of image data";

/// A pixel, with the channels in the order they have in memory.
pub type Rgba = [u8; 4];

/// How many different length codes there are, which come after the 256 values of the green channel.
pub const LENGTH_CODES: usize = 24;
pub const DISTANCE_CODES: usize = 40;

/// The order in which the lengths of the codes for lengths are stored.
pub const LENGTH_ORDER: [u8; 19] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

/// Offsets that have shorter codes than other distances, as `(columns to the left, rows above)`.
#[rustfmt::skip]
pub const NEAR_OFFSETS: [(i8, i8); 120] = [
    (0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2), (2, 1), (-2, 1), (2, 2), (-2, 2),
    (0, 3), (3, 0), (1, 3), (-1, 3), (3, 1), (-3, 1), (2, 3), (-2, 3), (3, 2), (-3, 2), (0, 4), (4, 0),
    (1, 4), (-1, 4), (4, 1), (-4, 1), (3, 3), (-3, 3), (2, 4), (-2, 4), (4, 2), (-4, 2), (0, 5), (3, 4),
    (-3, 4), (4, 3), (-4, 3), (5, 0), (1, 5), (-1, 5), (5, 1), (-5, 1), (2, 5), (-2, 5), (5, 2), (-5, 2),
    (4, 4), (-4, 4), (3, 5), (-3, 5), (5, 3), (-5, 3), (0, 6), (6, 0), (1, 6), (-1, 6), (6, 1), (-6, 1),
    (2, 6), (-2, 6), (6, 2), (-6, 2), (4, 5), (-4, 5), (5, 4), (-5, 4), (3, 6), (-3, 6), (6, 3), (-6, 3),
    (0, 7), (7, 0), (1, 7), (-1, 7), (5, 5), (-5, 5), (7, 1), (-7, 1), (4, 6), (-4, 6), (6, 4), (-6, 4),
    (2, 7), (-2, 7), (7, 2), (-7, 2), (3, 7), (-3, 7), (7, 3), (-7, 3), (5, 6), (-5, 6), (6, 5), (-6, 5),
    (8, 0), (4, 7), (-4, 7), (7, 4), (-7, 4), (8, 1), (8, 2), (6, 6), (-6, 6), (8, 3), (5, 7), (-5, 7),
    (7, 5), (-7, 5), (8, 4), (6, 7), (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7),
];

/// A table that finds the symbol of a code. It is stored next to all others, so this only is the location.
#[derive(Copy, Clone, Default)]
struct Table {
    start: usize,
    mask: u64,
    /// The length of the longest code.
    max_len: u32,
}

/// The tables for each channel of a pixel, and for distances.
#[derive(Copy, Clone, Default)]
struct Group {
    green: Table,
    red: Table,
    blue: Table,
    alpha: Table,
    distance: Table,
    /// The location of a table that finds both the green and the red value of pixels, if there is one.
    pairs: Option<usize>,
    /// The color that all literals have, except for the green channel, if there only is a single one.
    constant: Option<Rgba>,
}

impl Group {
    /// Returns the color of all pixels if there is only one, for which nothing is stored.
    fn single_color(&self, tables: &Tables) -> Option<Rgba> {
        let [r, _, b, a] = self.constant.filter(|_| self.green.max_len == 0)?;
        let green = tables.0[self.green.start] >> 16;
        Some([r, u8::try_from(green).ok()?, b, a])
    }
}

/// Every entry consists of the symbol in the upper 16 bits, and the length of the code in the lower ones.
///
/// Codes that are longer than [`Self::BITS`] refer to another table instead, for which the symbol is the
/// offset from the start of the first one, and the length is how many bits are looked up there.
#[derive(Default)]
struct Tables(Vec<u32>);

impl Tables {
    const BITS: u32 = 9;
    const IS_LINK: u32 = 1 << 8;
    const PAIR_BITS: u32 = 12;
    const IS_PAIR: u32 = 1 << 9;

    fn add(&mut self, lengths: &[u8]) -> DecodeResult<Table> {
        let mut used = lengths.iter().enumerate().filter(|(_, len)| **len > 0);
        let start = self.0.len();
        let first = used.next().map_or(0, |(symbol, _)| symbol);
        if used.next().is_none() {
            // No bits are needed if there is only one possible value
            self.0.push((first as u32) << 16);
            return Ok(Table {
                start,
                mask: 0,
                max_len: 0,
            });
        }
        if is_complete(lengths) != Some(true) {
            return Err("invalid prefix code");
        }

        let max_len = lengths.iter().copied().max().unwrap_or(0) as u32;
        let bits = max_len.min(Self::BITS);
        self.0.resize(start + (1 << bits), 0);
        if max_len > bits {
            // Find out how many bits are needed for each of the other tables first
            let mut sizes = [0_u8; 1 << Self::BITS];
            for_each_code(lengths, |_, len, code| {
                if len > bits {
                    let size = &mut sizes[code as usize & ((1 << bits) - 1)];
                    *size = (*size).max((len - bits) as u8);
                }
            });
            for (i, size) in sizes.into_iter().enumerate().filter(|(_, size)| *size > 0) {
                let offset = (self.0.len() - start) as u32;
                self.0[start + i] = offset << 16 | Self::IS_LINK | size as u32;
                self.0.resize(self.0.len() + (1 << size), 0);
            }
        }

        let table = &mut self.0[start..];
        for_each_code(lengths, |symbol, len, code| {
            let entry = (symbol as u32) << 16;
            let (table, len, code, bits) = if len > bits {
                let link = table[code as usize & ((1 << bits) - 1)];
                let table = &mut table[(link >> 16) as usize..];
                (table, len - bits, code >> bits, link & 255)
            } else {
                (&mut table[..], len, code, bits)
            };
            for index in (code as usize..1 << bits).step_by(1 << len) {
                table[index] = entry | len;
            }
        });
        Ok(Table {
            start,
            mask: (1 << bits) - 1,
            max_len,
        })
    }

    /// Adds a table for looking up two values at once, which avoids having to wait for the length of the first
    /// one. Codes for which this is not possible do not have [`Self::IS_PAIR`] set.
    ///
    /// The green value is in the upper 8 bits and the red one is in the ones below that.
    fn add_pairs(&mut self, green: Table, red: Table) -> usize {
        let start = self.0.len();
        for index in 0..1 << Self::PAIR_BITS {
            let first = self.0[green.start + (index & green.mask) as usize];
            let rest = index >> (first & 255);
            let second = self.0[red.start + (rest & red.mask) as usize];
            let len = (first & 255) + (second & 255);
            let is_pair = (first | second) & Self::IS_LINK == 0
                && first >> 16 < 256
                && len <= Self::PAIR_BITS;
            self.0.push(if is_pair {
                (first >> 16) << 24 | (second >> 16) << 16 | Self::IS_PAIR | len
            } else {
                0
            });
        }
        start
    }

    #[inline(always)]
    fn read(&self, reader: &mut BitReader<'_>, table: Table) -> u32 {
        let mut entry = self.0[table.start + (reader.buffer & table.mask) as usize];
        if entry & Self::IS_LINK != 0 {
            reader.consume(Self::BITS);
            let index = (entry >> 16) + reader.peek(entry & 255);
            entry = self.0[table.start + index as usize];
        }
        reader.consume(entry & 255);
        entry >> 16
    }
}

fn read_code_lengths(reader: &mut BitReader<'_>, lengths: &mut [u8]) -> DecodeResult<()> {
    const TOO_MANY: &str = "too many prefix code lengths";

    lengths.fill(0);
    if reader.read(1) == 1 {
        let has_second = reader.read(1) == 1;
        let bits = if reader.read(1) == 1 { 8 } else { 1 };
        *lengths
            .get_mut(reader.read(bits) as usize)
            .ok_or(TOO_MANY)? = 1;
        if has_second {
            *lengths.get_mut(reader.read(8) as usize).ok_or(TOO_MANY)? = 1;
        }
        return Ok(());
    }

    let mut code_lengths = [0; 19];
    let count = reader.read(4) as usize + 4;
    for &index in &LENGTH_ORDER[..count] {
        code_lengths[index as usize] = reader.read(3) as u8;
    }
    let mut remaining = if reader.read(1) == 1 {
        let bits = 2 + 2 * reader.read(3);
        let max = 2 + reader.read(bits) as usize;
        if max > lengths.len() {
            return Err(TOO_MANY);
        }
        max
    } else {
        lengths.len()
    };

    let mut tables = Tables::default();
    let table = tables.add(&code_lengths)?;
    let mut position = 0;
    let mut previous = 8;
    while position < lengths.len() && remaining > 0 {
        remaining -= 1;
        reader.refill();
        let symbol = tables.read(reader, table) as u8;
        let (value, count) = match symbol {
            16 => (previous, 3 + reader.take(2)),
            17 => (0, 3 + reader.take(3)),
            18 => (0, 11 + reader.take(7)),
            _ => (symbol, 1),
        };
        if value > 0 {
            previous = value;
        }
        let end = position + count as usize;
        lengths.get_mut(position..end).ok_or(TOO_MANY)?.fill(value);
        position = end;
    }
    if reader.is_exhausted() {
        return Err(END);
    }
    Ok(())
}

/// Remembers colors by their hash, so that they can be repeated with only a short code.
struct ColorCache {
    colors: Vec<Rgba>,
    bits: u32,
    /// How many of the pixels have been added already. This is only done once they are needed.
    position: usize,
}

/// Returns where a color is found in a cache.
#[inline(always)]
pub const fn hash_color([r, g, b, a]: Rgba, bits: u32) -> usize {
    let color = u32::from_be_bytes([a, r, g, b]);
    (color.wrapping_mul(0x1E35_A7BD) >> (32 - bits)) as usize
}

impl ColorCache {
    #[inline(always)]
    fn get(&mut self, index: usize, pixels: &[Rgba]) -> Option<Rgba> {
        for &pixel in &pixels[self.position..] {
            self.colors[hash_color(pixel, self.bits)] = pixel;
        }
        self.position = pixels.len();
        self.colors.get(index).copied()
    }
}

/// Decodes the pixels of an image, before any transforms are undone.
struct PixelDecoder {
    width: usize,
    tables: Tables,
    groups: Vec<Group>,
    /// The group of each block, or nothing if there is only one group.
    blocks: Vec<u16>,
    block_bits: u32,
    cache: Option<ColorCache>,
    /// There is space for a few more pixels at the end, so that they can be copied in large chunks.
    pixels: Vec<Rgba>,
    position: usize,
    end: usize,
}

const PADDING: usize = 8;

impl PixelDecoder {
    fn new(
        reader: &mut BitReader<'_>,
        width: usize,
        height: usize,
        is_main: bool,
    ) -> DecodeResult<Self> {
        let cache_bits = if reader.read(1) == 1 {
            reader.read(4)
        } else {
            0
        };
        if cache_bits > 11 {
            return Err("invalid color cache size");
        }
        let cache = (cache_bits > 0).then(|| ColorCache {
            colors: vec![[0; 4]; 1 << cache_bits],
            bits: cache_bits,
            position: 0,
        });
        let cache_len = cache.as_ref().map_or(0, |cache| cache.colors.len());

        let mut blocks = Vec::new();
        let mut block_bits = 0;
        if is_main && reader.read(1) == 1 {
            block_bits = reader.read(3) + 2;
            let (width, height) = (
                width.div_ceil(1 << block_bits),
                height.div_ceil(1 << block_bits),
            );
            blocks = decode_pixels(reader, width, height)?
                .iter()
                .map(|&[r, g, _, _]| u16::from_be_bytes([r, g]))
                .collect();
        }
        let group_count = blocks
            .iter()
            .copied()
            .max()
            .map_or(1, |max| max as usize + 1);
        // Groups that are not used still have to be read, but there is no need to create tables for them
        let mut is_used = vec![blocks.is_empty(); group_count];
        for &block in &blocks {
            is_used[block as usize] = true;
        }

        let mut tables = Tables::default();
        let mut groups = Vec::new();
        let mut lengths = [0; 256 + LENGTH_CODES + (1 << 11)];
        for is_used in is_used {
            let mut group = [Table::default(); 5];
            let green_len = 256 + LENGTH_CODES + cache_len;
            for (table, len) in group
                .iter_mut()
                .zip([green_len, 256, 256, 256, DISTANCE_CODES])
            {
                let lengths = &mut lengths[..len];
                read_code_lengths(reader, lengths)?;
                if is_used {
                    *table = tables.add(lengths)?;
                }
            }
            let [green, red, blue, alpha, distance] = group;
            let mut group = Group {
                green,
                red,
                blue,
                alpha,
                distance,
                pairs: None,
                constant: None,
            };
            if is_used && red.max_len + blue.max_len + alpha.max_len == 0 {
                let [r, b, a] = [red, blue, alpha].map(|table| (tables.0[table.start] >> 16) as u8);
                group.constant = Some([r, 0, b, a]);
            }
            // Creating these takes some time, so there have to be enough pixels to make up for that
            let is_worth_it = width * height / group_count >= 4 << Tables::PAIR_BITS;
            if is_used && is_worth_it && group.constant.is_none() {
                group.pairs = Some(tables.add_pairs(green, red));
            }
            groups.push(group);
        }

        let end = width * height;
        Ok(Self {
            width,
            tables,
            groups,
            blocks,
            block_bits,
            cache,
            pixels: vec![[0; 4]; end + PADDING],
            position: 0,
            end,
        })
    }

    /// Decodes until at least as many pixels as given are known.
    fn decode_until(&mut self, reader: &mut BitReader<'_>, limit: usize) -> DecodeResult<()> {
        while self.position < limit {
            let (group, end) = if self.blocks.is_empty() {
                (self.groups[0], limit)
            } else {
                let (x, y) = (self.position % self.width, self.position / self.width);
                let block_x = x >> self.block_bits;
                let blocks_per_row = self.width.div_ceil(1 << self.block_bits);
                let block = self.blocks[(y >> self.block_bits) * blocks_per_row + block_x];
                let end = ((block_x + 1) << self.block_bits).min(self.width);
                (self.groups[block as usize], y * self.width + end)
            };
            if let Some(color) = group.single_color(&self.tables) {
                self.pixels[self.position..end].fill(color);
                self.position = end;
                continue;
            }
            let bits = [group.green, group.red, group.blue, group.alpha]
                .map(|table| table.max_len)
                .iter()
                .sum::<u32>();
            *reader = if let Some(color) = group.constant {
                self.decode_block(reader.clone(), &group, end, |this, reader, green| {
                    let _ = (this, reader);
                    [color[0], green, color[2], color[3]]
                })?
            } else if bits <= 56 {
                self.decode_block(reader.clone(), &group, end, |this, reader, green| {
                    let red = this.read(reader, group.red) as u8;
                    let blue = this.read(reader, group.blue) as u8;
                    let alpha = this.read(reader, group.alpha) as u8;
                    [red, green, blue, alpha]
                })?
            } else {
                self.decode_block(reader.clone(), &group, end, |this, reader, green| {
                    let red = this.read(reader, group.red) as u8;
                    let blue = this.read(reader, group.blue) as u8;
                    reader.refill();
                    let alpha = this.read(reader, group.alpha) as u8;
                    [red, green, blue, alpha]
                })?
            };
        }
        Ok(())
    }

    /// Decodes pixels for as long as all of their values can be looked up directly. The first parameter is how
    /// many of them to decode before having to read more data.
    #[inline(always)]
    fn decode_pairs<'a, const COUNT: usize, const HAS_ALPHA: bool>(
        &mut self,
        mut reader: BitReader<'a>,
        group: &Group,
        end: usize,
    ) -> BitReader<'a> {
        // Each one takes up to 12 bits for the first two values, and 9 for each of the other ones
        const { assert!(COUNT * (if HAS_ALPHA { 30 } else { 21 }) <= 56) }

        let tables = &self.tables.0[..];
        let Some(pairs) = group.pairs.and_then(|start| tables[start..].first_chunk()) else {
            return reader;
        };
        let pairs: &[u32; 1 << Tables::PAIR_BITS] = pairs;
        let get_table = |table: Table| &tables[table.start..=table.start + table.mask as usize];
        let (blue, alpha) = (get_table(group.blue), get_table(group.alpha));
        let constant = [0, 0, 0, (alpha[0] >> 16) as u8];

        let mut out = self.pixels[self.position..end].chunks_exact_mut(COUNT);
        let mut count = 0;
        'outer: while reader.can_refill_fast() && reader.len >= 0 {
            let Some(chunk) = out.next() else { break };
            reader.refill_fast();
            for pixel in chunk {
                let entry = pairs[reader.buffer as usize % pairs.len()];
                let mut rest = reader.buffer >> (entry & 63);
                let blue = blue[(rest & group.blue.mask) as usize];
                let mut len = (entry & 63) + (blue & 63);
                let mut links = blue;
                *pixel = constant;
                if HAS_ALPHA {
                    rest >>= blue & 63;
                    let alpha = alpha[(rest & group.alpha.mask) as usize];
                    len += alpha & 63;
                    links |= alpha;
                    pixel[3] = (alpha >> 16) as u8;
                }
                if entry & Tables::IS_PAIR == 0 || links & Tables::IS_LINK != 0 {
                    break 'outer;
                }
                [_, _, pixel[0], pixel[1]] = entry.to_le_bytes();
                pixel[2] = (blue >> 16) as u8;
                reader.consume(len);
                count += 1;
            }
        }
        self.position += count;
        reader
    }

    /// Decodes pixels that all use the same group. This takes the reader by value so that it does not have to
    /// be stored in memory after every pixel.
    #[inline(always)]
    fn decode_block<'a>(
        &mut self,
        mut reader: BitReader<'a>,
        group: &Group,
        end: usize,
        read_rest: impl Fn(&Tables, &mut BitReader<'a>, u8) -> Rgba,
    ) -> DecodeResult<BitReader<'a>> {
        let mut position = self.position;
        while position < end {
            if group.pairs.is_some() {
                self.position = position;
                reader = if group.alpha.max_len == 0 {
                    self.decode_pairs::<2, false>(reader, group, end)
                } else {
                    self.decode_pairs::<1, true>(reader, group, end)
                };
                position = self.position;
                if position >= end {
                    break;
                }
            }
            reader.refill();
            let symbol = self.tables.read(&mut reader, group.green) as usize;
            if symbol < 256 {
                self.pixels[position] = read_rest(&self.tables, &mut reader, symbol as u8);
                position += 1;
            } else if symbol < 256 + LENGTH_CODES {
                let len = read_value(&mut reader, symbol as u32 - 256);
                reader.refill();
                let code = self.tables.read(&mut reader, group.distance);
                let distance = read_value(&mut reader, code);
                let distance = NEAR_OFFSETS.get(distance - 1).map_or_else(
                    || distance - NEAR_OFFSETS.len(),
                    |&(x, y)| (x as isize + y as isize * self.width as isize).max(1) as usize,
                );
                if distance > position || len > self.end - position {
                    return Err("invalid backward reference");
                }
                copy_pixels(&mut self.pixels, position, distance, len);
                position += len;
                if reader.is_exhausted() {
                    return Err(END);
                }
            } else {
                let index = symbol - 256 - LENGTH_CODES;
                let cache = self.cache.as_mut().ok_or("missing color cache")?;
                self.pixels[position] = cache
                    .get(index, &self.pixels[..position])
                    .ok_or("invalid color cache index")?;
                position += 1;
            }
        }
        if reader.is_exhausted() {
            return Err(END);
        }
        self.position = position;
        Ok(reader)
    }
}

/// Reads the rest of a length or distance.
#[inline(always)]
const fn read_value(reader: &mut BitReader<'_>, code: u32) -> usize {
    if code < 4 {
        return code as usize + 1;
    }
    let extra_bits = (code - 2) >> 1;
    let start = (2 + (code & 1)) << extra_bits;
    (start + reader.take(extra_bits)) as usize + 1
}

/// Repeats earlier pixels. There has to be enough space for [`PADDING`] more pixels.
#[inline(always)]
fn copy_pixels(pixels: &mut [Rgba], position: usize, distance: usize, len: usize) {
    let end = position + len;
    if distance >= PADDING {
        let mut i = position;
        while i < end {
            let chunk: [Rgba; PADDING] = *pixels[i - distance..].first_chunk().unwrap();
            pixels[i..i + PADDING].copy_from_slice(&chunk);
            i += PADDING;
        }
    } else if distance == 1 {
        let pixel = pixels[position - 1];
        pixels[position..end].fill(pixel);
    } else {
        for i in position..end {
            pixels[i] = pixels[i - distance];
        }
    }
}

/// Decodes one of the images that describe how the actual image is decoded.
fn decode_pixels(
    reader: &mut BitReader<'_>,
    width: usize,
    height: usize,
) -> DecodeResult<Vec<Rgba>> {
    let mut decoder = PixelDecoder::new(reader, width, height, false)?;
    decoder.decode_until(reader, width * height)?;
    decoder.pixels.truncate(width * height);
    Ok(decoder.pixels)
}

fn read_transforms(
    reader: &mut BitReader<'_>,
    width: usize,
    height: usize,
) -> DecodeResult<(Vec<Transform>, usize)> {
    let mut transforms = Vec::new();
    let mut current_width = width;
    let mut seen = 0;
    while reader.read(1) == 1 {
        let kind = reader.read(2);
        if seen & 1 << kind != 0 {
            return Err("repeated transform");
        }
        seen |= 1 << kind;
        match kind {
            0 | 1 => {
                let bits = reader.read(3) + 2;
                let blocks_per_row = current_width.div_ceil(1 << bits);
                let blocks = decode_pixels(reader, blocks_per_row, height.div_ceil(1 << bits))?;
                transforms.push(if kind == 0 {
                    Transform::predict(bits, blocks_per_row, &blocks, current_width)
                } else {
                    Transform::Color {
                        bits,
                        blocks_per_row,
                        blocks,
                    }
                });
            }
            2 => transforms.push(Transform::AddGreen),
            _ => {
                let len = reader.read(8) as usize + 1;
                let mut palette = decode_pixels(reader, len, 1)?;
                for i in 1..len {
                    let previous = palette[i - 1];
                    for (value, previous) in palette[i].iter_mut().zip(previous) {
                        *value = value.wrapping_add(previous);
                    }
                }
                // Anything that is not a part of the palette is transparent
                palette.resize(256, [0; 4]);
                let bits = match len {
                    0..=2 => 3,
                    3..=4 => 2,
                    5..=16 => 1,
                    _ => 0,
                };
                transforms.push(Transform::palette(bits, &palette, current_width));
                current_width = current_width.div_ceil(1 << bits);
            }
        }
    }
    Ok((transforms, current_width))
}

/// Which channels of an image are needed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    Rgba,
    Rgb,
    /// This is where the transparency of lossy images is stored.
    Green,
}

impl Layout {
    const fn channels(self) -> usize {
        match self {
            Self::Rgba => 4,
            Self::Rgb => 3,
            Self::Green => 1,
        }
    }

    fn write(self, row: &[Rgba], out: &mut [u8]) {
        match self {
            Self::Rgba => out.copy_from_slice(row.as_flattened()),
            Self::Rgb => {
                let (mut chunks, mut out) = (row.chunks_exact(8), out.chunks_exact_mut(24));
                for (chunk, out) in (&mut chunks).zip(&mut out) {
                    let channels = simd::deinterleave_4(chunk.as_flattened().try_into().unwrap());
                    simd::interleave(channels, out.try_into().unwrap());
                }
                let rest = out.into_remainder().chunks_exact_mut(3);
                for (out, pixel) in rest.zip(chunks.remainder()) {
                    out.copy_from_slice(&pixel[..3]);
                }
            }
            Self::Green => {
                for (out, pixel) in out.iter_mut().zip(row) {
                    *out = pixel[1];
                }
            }
        }
    }
}

/// Decodes an image without a header.
pub fn decode_stream(
    reader: &mut BitReader<'_>,
    width: usize,
    height: usize,
    layout: Layout,
) -> DecodeResult<Vec<u8>> {
    let (mut transforms, inner_width) = read_transforms(reader, width, height)?;
    let mut decoder = PixelDecoder::new(reader, inner_width, height, true)?;
    decoder.decode_until(reader, inner_width * height)?;
    let mut pixels = decoder.pixels;

    // Pixels never become larger, so the memory can be reused unless there are multiple of them in each one.
    // This is a lot faster, as the first use of memory is slow.
    let row_len = width * layout.channels();
    let mut out = (inner_width < width).then(|| vec![0; row_len * height]);
    if !transforms.is_empty() || layout != Layout::Rgba {
        let mut row = vec![[0; 4]; width];
        for y in 0..height {
            row[..inner_width].copy_from_slice(&pixels[y * inner_width..][..inner_width]);
            for transform in transforms.iter_mut().rev() {
                transform.undo(&mut row, y);
            }
            let out = out
                .as_deref_mut()
                .unwrap_or_else(|| pixels.as_flattened_mut());
            layout.write(&row, &mut out[y * row_len..][..row_len]);
        }
    }

    let mut out = out.unwrap_or_else(|| pixels.into_flattened());
    out.truncate(row_len * height);
    out.shrink_to_fit();
    Ok(out)
}

/// The size of an image, and whether any of it could be transparent.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub width: usize,
    pub height: usize,
    pub has_alpha: bool,
}

/// Reads the header that images have if they are not a part of another one.
pub fn read_header(reader: &mut BitReader<'_>) -> DecodeResult<Info> {
    if reader.read(8) != 0x2F {
        return Err("invalid lossless image signature");
    }
    let info = Info {
        width: reader.read(14) as usize + 1,
        height: reader.read(14) as usize + 1,
        has_alpha: reader.read(1) == 1,
    };
    if reader.read(3) != 0 {
        return Err("unsupported version of lossless images");
    }
    if reader.is_exhausted() {
        return Err(END);
    }
    Ok(info)
}
