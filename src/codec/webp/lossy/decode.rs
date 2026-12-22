use super::{
    arithmetic::BoolReader,
    filter::{filter_chroma, filter_luma_normal, filter_luma_simple, Strength},
    predict::{
        add_blocks, add_constants, inverse_constants, predict_large, predict_small, Pixels, CHROMA,
        DC, DOWN_LEFT, DOWN_RIGHT, HORIZONTAL, HORIZONTAL_DOWN, HORIZONTAL_UP, LUMA, STRIDE,
        TRUE_MOTION, VERTICAL, VERTICAL_LEFT, VERTICAL_RIGHT,
    },
    tables::{
        TokenProbabilities, AC_FACTORS, BANDS, BLOCK_MODE_PROBABILITIES, DC_FACTORS,
        DEFAULT_PROBABILITIES, EXTRA_BITS, UPDATE_PROBABILITIES, ZIGZAG,
    },
    yuv::{convert_row, upsample},
};
use crate::codec::DecodeResult;

const END: &str = "unexpected end of image data";

/// The factors for the first and all other coefficients of a block.
type Factors = [i32; 2];

/// Parts of the image can have a different quality than others.
#[derive(Copy, Clone, Default)]
struct Segment {
    luma: Factors,
    /// For the constant components of all blocks, which are stored on their own.
    constants: Factors,
    chroma: Factors,
    /// These are for macroblocks with a single prediction, and for ones where every block has its own.
    strengths: [Strength; 2],
}

/// Everything that applies to the entire image.
struct Header {
    width: usize,
    height: usize,
    segments: [Segment; 4],
    /// The probabilities for finding out the segment of a macroblock, if that is stored.
    segment_map: Option<[u8; 3]>,
    has_simple_filter: bool,
    has_filter: bool,
    probabilities: TokenProbabilities,
    /// The probability for macroblocks to not have any coefficients, if that is stored.
    skip_probability: Option<u8>,
}

/// Whether blocks that are next to the current one have any coefficients.
#[derive(Copy, Clone, Default)]
struct Neighbor {
    luma: [bool; 4],
    chroma: [[bool; 2]; 2],
    constants: bool,
    /// The modes of 4x4 blocks.
    modes: [u8; 4],
}

/// The pixels at the bottom of a macroblock, before any filters are applied.
#[derive(Copy, Clone)]
struct Bottom {
    luma: [u8; 16],
    chroma: [[u8; 8]; 2],
}

struct Macroblock {
    segment: usize,
    /// The mode of the entire macroblock, or `None` if every 4x4 block has a different one.
    mode: Option<u8>,
    modes: [u8; 16],
    chroma_mode: u8,
    is_skipped: bool,
}

/// How many values of a block are not zero.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Content {
    Empty,
    /// Only the first value.
    Constant,
    Full,
}

/// Returns the width and height of an image without decoding it.
pub fn read_size(data: &[u8]) -> DecodeResult<(usize, usize)> {
    let &[tag, _, _, 0x9D, 0x01, 0x2A, w0, w1, h0, h1] = data.first_chunk().ok_or(END)? else {
        return Err("missing signature of a lossy image");
    };
    if tag & 1 != 0 {
        return Err("image does not start with a key frame");
    }
    // The upper bits are for scaling the image, which nothing supports
    let width = u16::from_le_bytes([w0, w1]) as usize & 0x3FFF;
    let height = u16::from_le_bytes([h0, h1]) as usize & 0x3FFF;
    if width == 0 || height == 0 {
        return Err("image is empty");
    }
    Ok((width, height))
}

fn read_header<'a>(data: &'a [u8]) -> DecodeResult<(Header, BoolReader<'a>, Vec<BoolReader<'a>>)> {
    let (width, height) = read_size(data)?;
    let tag = u32::from_le_bytes([data[0], data[1], data[2], 0]);
    let data = &data[10..];
    let (first, rest) = data.split_at_checked((tag >> 5) as usize).ok_or(END)?;

    let mut reader = BoolReader::new(first);
    // The color space, and whether pixels have to be limited, which is always done
    reader.read_int(2);

    let mut is_absolute = false;
    let mut qualities = [0; 4];
    let mut levels = [0; 4];
    let has_segments = reader.read_flag();
    let mut segment_map = None;
    if has_segments {
        let has_map = reader.read_flag();
        if reader.read_flag() {
            is_absolute = reader.read_flag();
            qualities = [(); 4].map(|()| reader.read_optional(7));
            levels = [(); 4].map(|()| reader.read_optional(6));
        }
        if has_map {
            segment_map = Some([(); 3].map(|()| {
                if reader.read_flag() {
                    reader.read_int(8) as u8
                } else {
                    255
                }
            }));
        }
    }

    let has_simple_filter = reader.read_flag();
    let level = reader.read_int(6);
    let sharpness = reader.read_int(3);
    let (mut level_change, mut small_level_change) = (0, 0);
    if reader.read_flag() && reader.read_flag() {
        // Only the first one of both is ever used by images
        level_change = [(); 4].map(|()| reader.read_optional(6))[0];
        small_level_change = [(); 4].map(|()| reader.read_optional(6))[0];
    }

    let partitions = 1 << reader.read_int(2);
    let quality = reader.read_int(7);
    let [luma_dc, constants_dc, constants_ac, chroma_dc, chroma_ac] =
        [(); 5].map(|()| reader.read_optional(4));
    // Whether to use probabilities for the next frame, which does not exist
    reader.read_flag();

    let segments = std::array::from_fn(|i| {
        let base = |value: i32, values: [i32; 4]| {
            if is_absolute {
                values[i]
            } else {
                value + values[i]
            }
        };
        let quality = base(quality, qualities);
        let get = |change: i32| (quality + change).clamp(0, 127) as usize;
        let strengths = [level_change, level_change + small_level_change]
            .map(|change| find_strength((base(level, levels) + change).clamp(0, 63), sharpness));
        Segment {
            luma: [DC_FACTORS[get(luma_dc)] as i32, AC_FACTORS[get(0)] as i32],
            constants: [
                DC_FACTORS[get(constants_dc)] as i32 * 2,
                (AC_FACTORS[get(constants_ac)] as i32 * 155 / 100).max(8),
            ],
            chroma: [
                DC_FACTORS[get(chroma_dc).min(117)] as i32,
                AC_FACTORS[get(chroma_ac)] as i32,
            ],
            strengths,
        }
    });

    let mut probabilities = DEFAULT_PROBABILITIES;
    let updates = UPDATE_PROBABILITIES
        .as_flattened()
        .as_flattened()
        .as_flattened();
    let values = probabilities
        .as_flattened_mut()
        .as_flattened_mut()
        .as_flattened_mut();
    for (value, &update) in values.iter_mut().zip(updates) {
        if reader.read(update) {
            *value = reader.read_int(8) as u8;
        }
    }
    let skip_probability = reader.read_flag().then(|| reader.read_int(8) as u8);

    let (sizes, mut rest) = rest.split_at_checked(3 * (partitions - 1)).ok_or(END)?;
    let mut readers = Vec::with_capacity(partitions);
    for size in sizes.chunks_exact(3) {
        let size = u32::from_le_bytes([size[0], size[1], size[2], 0]) as usize;
        let (partition, remaining) = rest.split_at(size.min(rest.len()));
        readers.push(BoolReader::new(partition));
        rest = remaining;
    }
    readers.push(BoolReader::new(rest));

    let header = Header {
        width,
        height,
        segments,
        segment_map,
        has_simple_filter,
        has_filter: level > 0,
        probabilities,
        skip_probability,
    };
    Ok((header, reader, readers))
}

fn find_strength(level: i32, sharpness: i32) -> Strength {
    if level == 0 {
        return Strength::default();
    }
    let mut inner_limit = level;
    if sharpness > 0 {
        inner_limit >>= if sharpness > 4 { 2 } else { 1 };
        inner_limit = inner_limit.min(9 - sharpness);
    }
    let inner_limit = inner_limit.max(1);
    Strength {
        limit: (level * 2 + inner_limit) as u8,
        inner_limit: inner_limit as u8,
        threshold: match level {
            40.. => 2,
            15.. => 1,
            _ => 0,
        },
        has_inner_edges: false,
    }
}

fn read_block_mode(reader: &mut BoolReader<'_>, above: u8, left: u8) -> u8 {
    let p = &BLOCK_MODE_PROBABILITIES[above as usize][left as usize];
    if !reader.read(p[0]) {
        DC
    } else if !reader.read(p[1]) {
        TRUE_MOTION
    } else if !reader.read(p[2]) {
        VERTICAL
    } else if !reader.read(p[3]) {
        if !reader.read(p[4]) {
            HORIZONTAL
        } else if !reader.read(p[5]) {
            DOWN_RIGHT
        } else {
            VERTICAL_RIGHT
        }
    } else if !reader.read(p[6]) {
        DOWN_LEFT
    } else if !reader.read(p[7]) {
        VERTICAL_LEFT
    } else if !reader.read(p[8]) {
        HORIZONTAL_DOWN
    } else {
        HORIZONTAL_UP
    }
}

impl Header {
    fn read_macroblock(
        &self,
        reader: &mut BoolReader<'_>,
        above: &mut Neighbor,
        left: &mut Neighbor,
    ) -> Macroblock {
        let segment = self.segment_map.map_or(0, |probabilities| {
            if reader.read(probabilities[0]) {
                2 + reader.read(probabilities[2]) as usize
            } else {
                reader.read(probabilities[1]) as usize
            }
        });
        let is_skipped = self.skip_probability.is_some_and(|p| reader.read(p));

        let mut modes = [0; 16];
        let mode = reader.read(145).then(|| {
            if reader.read(156) {
                if reader.read(128) {
                    TRUE_MOTION
                } else {
                    HORIZONTAL
                }
            } else if reader.read(163) {
                VERTICAL
            } else {
                DC
            }
        });
        if let Some(mode) = mode {
            above.modes = [mode; 4];
            left.modes = [mode; 4];
        } else {
            for (modes, left) in modes.chunks_exact_mut(4).zip(&mut left.modes) {
                for (mode, above) in modes.iter_mut().zip(&mut above.modes) {
                    *mode = read_block_mode(reader, *above, *left);
                    *above = *mode;
                    *left = *mode;
                }
            }
        }
        let chroma_mode = if !reader.read(142) {
            DC
        } else if !reader.read(114) {
            VERTICAL
        } else if reader.read(183) {
            TRUE_MOTION
        } else {
            HORIZONTAL
        };
        Macroblock {
            segment,
            mode,
            modes,
            chroma_mode,
            is_skipped,
        }
    }
}

/// Reads the value of a coefficient that is larger than 1.
#[inline(always)]
fn read_large_value(reader: &mut BoolReader<'_>, p: &[u8; 11]) -> i32 {
    if !reader.read(p[3]) {
        return if !reader.read(p[4]) {
            2
        } else {
            3 + reader.read(p[5]) as i32
        };
    }
    if !reader.read(p[6]) {
        return if !reader.read(p[7]) {
            5 + reader.read(159) as i32
        } else {
            7 + 2 * reader.read(165) as i32 + reader.read(145) as i32
        };
    }
    let upper = reader.read(p[8]) as usize;
    let category = upper * 2 + reader.read(p[9 + upper]) as usize;
    let value = EXTRA_BITS[category]
        .iter()
        .fold(0, |value, &p| value << 1 | reader.read(p) as i32);
    value + 3 + (8 << category)
}

/// Reads a block, and returns the position after the last coefficient that is not zero.
///
/// The reader is passed by value, as it would have to be stored in memory instead of registers otherwise.
#[inline(always)]
fn read_coefficients<'a>(
    mut reader: BoolReader<'a>,
    probabilities: &[[[u8; 11]; 3]; 8],
    context: usize,
    factors: Factors,
    first: usize,
    out: &mut [i16; 16],
) -> (BoolReader<'a>, usize) {
    let mut p = &probabilities[BANDS[first] as usize][context];
    let mut position = first;
    while position < 16 {
        if !reader.read(p[0]) {
            break;
        }
        while !reader.read(p[1]) {
            position += 1;
            if position == 16 {
                return (reader, 16);
            }
            p = &probabilities[BANDS[position] as usize][0];
        }
        let next = &probabilities[BANDS[position + 1] as usize];
        let value = if reader.read(p[2]) {
            let value = read_large_value(&mut reader, p);
            p = &next[2];
            value
        } else {
            p = &next[1];
            1
        };
        let value = reader.read_sign(value) * factors[(position > 0) as usize];
        out[ZIGZAG[position] as usize] = value as i16;
        position += 1;
    }
    (reader, position)
}

/// Reads all coefficients of a macroblock, and returns which blocks have any.
#[inline(never)]
fn read_residuals<'a>(
    mut reader: BoolReader<'a>,
    probabilities: &TokenProbabilities,
    segment: &Segment,
    has_constants: bool,
    above: &mut Neighbor,
    left: &mut Neighbor,
    out: &mut [i16; 384],
) -> (BoolReader<'a>, [Content; 24]) {
    let mut contents = [Content::Empty; 24];
    let blocks = to_blocks_mut(out);
    let find_content = |end: usize, block: &[i16; 16]| match end {
        2.. => Content::Full,
        _ if block[0] != 0 => Content::Constant,
        _ => Content::Empty,
    };

    let mut first = 0;
    if has_constants {
        let mut values = [0; 16];
        let context = above.constants as usize + left.constants as usize;
        let end;
        (reader, end) = read_coefficients(
            reader,
            &probabilities[1],
            context,
            segment.constants,
            0,
            &mut values,
        );
        above.constants = end > 0;
        left.constants = end > 0;
        if end > 1 {
            inverse_constants(&values, blocks);
        } else {
            let value = (values[0] + 3) >> 3;
            blocks
                .iter_mut()
                .take(16)
                .for_each(|block| block[0] = value);
        }
        first = 1;
    }

    let luma = &probabilities[if has_constants { 0 } else { 3 }];
    for (y, left) in left.luma.iter_mut().enumerate() {
        for (x, above) in above.luma.iter_mut().enumerate() {
            let context = *above as usize + *left as usize;
            let block = &mut blocks[y * 4 + x];
            let end;
            (reader, end) = read_coefficients(reader, luma, context, segment.luma, first, block);
            *above = end > first;
            *left = end > first;
            contents[y * 4 + x] = find_content(end, block);
        }
    }
    for (plane, (above, left)) in above.chroma.iter_mut().zip(&mut left.chroma).enumerate() {
        for (y, left) in left.iter_mut().enumerate() {
            for (x, above) in above.iter_mut().enumerate() {
                let context = *above as usize + *left as usize;
                let index = 16 + plane * 4 + y * 2 + x;
                let block = &mut blocks[index];
                let end;
                (reader, end) =
                    read_coefficients(reader, &probabilities[2], context, segment.chroma, 0, block);
                *above = end > 0;
                *left = end > 0;
                contents[index] = find_content(end, block);
            }
        }
    }
    (reader, contents)
}

/// Adds two blocks that are next to each other.
#[inline(always)]
fn add_pair(pixels: &mut Pixels, start: usize, coefficients: &[[i16; 16]], contents: &[Content]) {
    match [contents[0], contents[1]] {
        [Content::Empty, Content::Empty] => (),
        [Content::Full, _] | [_, Content::Full] => {
            add_blocks(
                pixels,
                start,
                coefficients.as_flattened().first_chunk().unwrap(),
            );
        }
        _ => add_constants(pixels, start, coefficients[0][0], coefficients[1][0]),
    }
}

/// Two rows of macroblocks, the last one of which is the current one.
struct Rows {
    luma: Vec<u8>,
    luma_stride: usize,
    chroma: [Vec<u8>; 2],
    chroma_stride: usize,
}

/// How many pixels there are on the left of each row, as filters always load multiple of them at once.
const MARGIN: usize = 8;

struct Decoder<'a> {
    header: &'a Header,
    bottoms: Vec<Bottom>,
    pixels: Pixels,
    rows: Rows,
}

impl Decoder<'_> {
    /// Sets the pixels around a macroblock.
    fn load_neighbors(&mut self, x: usize, y: usize) {
        let blocks = [(LUMA, 16), (CHROMA[0], 8), (CHROMA[1], 8)];
        for (start, size) in blocks {
            // There is one more for the corner
            for y in 0..=size {
                let start = start + y * STRIDE - STRIDE;
                self.pixels[start - 1] = if x > 0 {
                    self.pixels[start + size - 1]
                } else {
                    129
                };
            }
        }
        if y == 0 {
            for (start, size) in blocks {
                self.pixels[start - STRIDE - 1..][..=size].fill(127);
            }
            self.pixels[LUMA - STRIDE + 16..][..4].fill(127);
        } else {
            let above = &self.bottoms[x];
            self.pixels[LUMA - STRIDE..][..16].copy_from_slice(&above.luma);
            for (start, above) in CHROMA.into_iter().zip(above.chroma) {
                self.pixels[start - STRIDE..][..8].copy_from_slice(&above);
            }
            let upper_right: [u8; 4] =
                self.bottoms.get(x + 1).map_or([above.luma[15]; 4], |next| {
                    *next.luma.first_chunk().unwrap()
                });
            self.pixels[LUMA - STRIDE + 16..][..4].copy_from_slice(&upper_right);
        }
        // Blocks further down also use what is above of the entire macroblock
        let upper_right: [u8; 4] = *self.pixels[LUMA - STRIDE + 16..].first_chunk().unwrap();
        for y in [3, 7, 11] {
            self.pixels[LUMA + y * STRIDE + 16..][..4].copy_from_slice(&upper_right);
        }
    }

    fn reconstruct(
        &mut self,
        (x, y): (usize, usize),
        macroblock: &Macroblock,
        coefficients: &[i16; 384],
        contents: &[Content; 24],
    ) {
        self.load_neighbors(x, y);
        let pixels = &mut self.pixels;
        let blocks = to_blocks(coefficients);
        let neighbors = (x > 0, y > 0);
        if let Some(mode) = macroblock.mode {
            predict_large::<16>(pixels, LUMA, mode, neighbors);
            for i in (0..16).step_by(2) {
                let start = LUMA + i / 4 * 4 * STRIDE + i % 4 * 4;
                add_pair(pixels, start, &blocks[i..], &contents[i..]);
            }
        } else {
            for (i, &mode) in macroblock.modes.iter().enumerate() {
                let start = LUMA + i / 4 * 4 * STRIDE + i % 4 * 4;
                predict_small(pixels, start, mode);
                match contents[i] {
                    Content::Empty => (),
                    Content::Constant => add_constants(pixels, start, blocks[i][0], 0),
                    Content::Full => {
                        let mut both = [0; 32];
                        both[..16].copy_from_slice(&blocks[i]);
                        add_blocks(pixels, start, &both);
                    }
                }
            }
        }
        for (plane, start) in CHROMA.into_iter().enumerate() {
            predict_large::<8>(pixels, start, macroblock.chroma_mode, neighbors);
            for y in 0..2 {
                let index = 16 + plane * 4 + y * 2;
                let start = start + y * 4 * STRIDE;
                add_pair(pixels, start, &blocks[index..], &contents[index..]);
            }
        }

        // The next row uses pixels that are not filtered yet, so these have to be stored on their own
        let bottom = &mut self.bottoms[x];
        bottom.luma = *pixels[LUMA + 15 * STRIDE..].first_chunk().unwrap();
        for (bottom, start) in bottom.chroma.iter_mut().zip(CHROMA) {
            *bottom = *pixels[start + 7 * STRIDE..].first_chunk().unwrap();
        }
        let rows = &mut self.rows;
        for y in 0..16 {
            let start = (16 + y) * rows.luma_stride + MARGIN + x * 16;
            rows.luma[start..][..16].copy_from_slice(&pixels[LUMA + y * STRIDE..][..16]);
        }
        for (plane, source) in rows.chroma.iter_mut().zip(CHROMA) {
            for y in 0..8 {
                let start = (8 + y) * rows.chroma_stride + MARGIN + x * 8;
                plane[start..][..8].copy_from_slice(&pixels[source + y * STRIDE..][..8]);
            }
        }
    }

    fn filter_row(&mut self, y: usize, strengths: &[Strength]) {
        let rows = &mut self.rows;
        for (x, strength) in strengths.iter().enumerate() {
            if strength.limit == 0 {
                continue;
            }
            let neighbors = (x > 0, y > 0);
            let start = 16 * rows.luma_stride + MARGIN + x * 16;
            let luma = &mut rows.luma;
            if self.header.has_simple_filter {
                filter_luma_simple(luma, start, rows.luma_stride, neighbors, strength);
            } else {
                filter_luma_normal(luma, start, rows.luma_stride, neighbors, strength);
                let start = 8 * rows.chroma_stride + MARGIN + x * 8;
                filter_chroma(
                    &mut rows.chroma,
                    start,
                    rows.chroma_stride,
                    neighbors,
                    strength,
                );
            }
        }
    }
}

const fn to_blocks(coefficients: &[i16; 384]) -> &[[i16; 16]; 24] {
    // SAFETY: both have the same size and alignment
    unsafe { &*std::ptr::from_ref(coefficients).cast() }
}

fn to_blocks_mut(coefficients: &mut [i16; 384]) -> &mut [[i16; 16]; 24] {
    // SAFETY: both have the same size and alignment
    unsafe { &mut *std::ptr::from_mut(coefficients).cast() }
}

/// Decodes an image, and calls the function with every row of RGB pixels.
pub fn decode(data: &[u8], mut write_row: impl FnMut(&[u8])) -> DecodeResult<()> {
    let (header, mut reader, mut partitions) = read_header(data)?;
    let Header { width, height, .. } = header;

    let (columns, row_count) = (width.div_ceil(16), height.div_ceil(16));
    let (luma_stride, chroma_stride) = (columns * 16 + 3 * MARGIN, columns * 8 + 3 * MARGIN);
    let mut decoder = Decoder {
        header: &header,
        bottoms: vec![
            Bottom {
                luma: [0; 16],
                chroma: [[0; 8]; 2]
            };
            columns
        ],
        pixels: [0; STRIDE * 26],
        rows: Rows {
            luma: vec![0; luma_stride * 32],
            luma_stride,
            chroma: [(); 2].map(|()| vec![0; chroma_stride * 16]),
            chroma_stride,
        },
    };

    let mut above = vec![Neighbor::default(); columns];
    let mut strengths = vec![Strength::default(); columns];
    let mut coefficients = [0; 384];
    let mut colors = [(); 2].map(|()| vec![0; columns * 16 + 2]);
    let mut sums = vec![0; columns * 8 + 2];
    let mut out = vec![0; width * 3];
    let mut next_row = 0;
    let partition_count = partitions.len();
    for y in 0..row_count {
        let partition = &mut partitions[y % partition_count];
        let mut left = Neighbor::default();
        for (x, above) in above.iter_mut().enumerate() {
            let macroblock = header.read_macroblock(&mut reader, above, &mut left);
            let segment = &header.segments[macroblock.segment];
            let has_constants = macroblock.mode.is_some();
            let mut contents = [Content::Empty; 24];
            if macroblock.is_skipped {
                for neighbor in [&mut *above, &mut left] {
                    neighbor.luma = [false; 4];
                    neighbor.chroma = [[false; 2]; 2];
                    neighbor.constants &= !has_constants;
                }
            } else {
                (*partition, contents) = read_residuals(
                    *partition,
                    &header.probabilities,
                    segment,
                    has_constants,
                    above,
                    &mut left,
                    &mut coefficients,
                );
            }
            decoder.reconstruct((x, y), &macroblock, &coefficients, &contents);
            let is_empty = contents.iter().all(|&content| content == Content::Empty);
            if !macroblock.is_skipped {
                coefficients.fill(0);
            }
            strengths[x] = Strength {
                has_inner_edges: !has_constants || !is_empty,
                ..segment.strengths[!has_constants as usize]
            };
        }
        if reader.is_exhausted() || partition.is_exhausted() {
            return Err(END);
        }
        if header.has_filter {
            decoder.filter_row(y, &strengths);
        }

        // The last rows might still be changed by the filters of the next ones
        let end = if y + 1 == row_count {
            height
        } else {
            y * 16 + 7
        };
        let rows = &mut decoder.rows;
        for row in next_row..end {
            // The buffer starts one row of macroblocks earlier than the current one
            let get = |plane: &'_ [u8], stride: usize, row: usize| {
                let start = row * stride + MARGIN;
                start..start + plane.len().min(stride - 2 * MARGIN)
            };
            let luma = &rows.luma[get(&rows.luma, luma_stride, row + 16 - y * 16)];
            let near = row / 2;
            let far = if row % 2 == 0 {
                near.saturating_sub(1)
            } else {
                (near + 1).min(height.div_ceil(2) - 1)
            };
            for (plane, out) in rows.chroma.iter().zip(&mut colors) {
                let [near, far] =
                    [near, far].map(|row| &plane[get(plane, chroma_stride, row + 8 - y * 8)]);
                let len = width.div_ceil(2);
                upsample(&near[..len], &far[..len], &mut sums, out);
            }
            convert_row(luma, &colors[0][1..], &colors[1][1..], &mut out);
            write_row(&out);
        }
        next_row = end.max(next_row);
        rows.luma.copy_within(16 * luma_stride.., 0);
        for plane in &mut rows.chroma {
            plane.copy_within(8 * chroma_stride.., 0);
        }
    }
    Ok(())
}
