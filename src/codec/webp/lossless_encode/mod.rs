//! Encodes the lossless variant of WebP.

mod codes;
mod fast;
mod histogram;
mod matches;
mod palette;
mod transform;

use super::lossless::{hash_color, Rgba};
use crate::codec::bits::BitWriter;
use codes::Groups;
use histogram::entropy;
use matches::{find_runs, parse, Matches, Token};
use palette::Palette;

/// Anything below this uses [`fast`].
const MIN_EFFORT: f32 = 10.0;

/// Everything that depends on how much effort to put into an image.
#[derive(Copy, Clone)]
struct Options {
    /// The size of the blocks that transforms use, as the exponent of a power of two.
    transform_bits: u32,
    /// Whether to choose predictions by how many bits they are going to need, instead of how small the
    /// differences are.
    is_exact: bool,
    has_color_transform: bool,
    /// How many earlier occurrences to look at when searching for matches, or 0 to only find repetitions of
    /// the pixels to the left and above.
    depth: u32,
    /// How often to split the image into matches again based on the result of the last time.
    passes: u32,
    has_cache: bool,
}

impl Options {
    fn new(effort: f32) -> Self {
        let depth = 2 + (effort * effort / 200.0) as u32;
        let base = Self {
            transform_bits: 5,
            is_exact: false,
            has_color_transform: false,
            depth: 0,
            passes: 0,
            has_cache: true,
        };
        match effort {
            ..25.0 => base,
            ..50.0 => Self {
                is_exact: true,
                depth,
                passes: 1,
                ..base
            },
            _ => Self {
                transform_bits: 4,
                is_exact: true,
                has_color_transform: true,
                depth,
                passes: match effort {
                    ..80.0 => 1,
                    ..95.0 => 2,
                    _ => 4,
                },
                ..base
            },
        }
    }
}

/// Encodes an image with 3 or 4 channels, including the header that it has if it is not a part of another
/// one.
///
/// The effort is between 0 and 100, where higher values result in smaller files but take longer.
pub fn encode(data: &[u8], channels: usize, width: usize, height: usize, effort: f32) -> Vec<u8> {
    debug_assert!(data.len() == width * height * channels && !data.is_empty());
    let has_alpha = channels == 4 && data.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let mut writer = BitWriter::default();
    writer.write(0x2F, 8);
    writer.write((width - 1) as u64, 14);
    writer.write((height - 1) as u64, 14);
    writer.write(u64::from(has_alpha), 1);
    writer.write(0, 3);
    if effort < MIN_EFFORT {
        // There is no need to convert everything first, as this would take up a large part of the time
        return fast::write(
            writer,
            fast::Image {
                data,
                channels,
                width,
            },
        );
    }
    let pixels = if channels == 4 {
        let pixels = data.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]);
        pixels.collect::<Vec<_>>()
    } else {
        let pixels = data.chunks_exact(3).map(|p| [p[0], p[1], p[2], 255]);
        pixels.collect()
    };
    write_stream(writer, &pixels, width, height, effort)
}

/// Same as [`encode`], but without a header.
pub fn encode_stream(pixels: &[Rgba], width: usize, height: usize, effort: f32) -> Vec<u8> {
    write_stream(BitWriter::default(), pixels, width, height, effort)
}

/// Which transforms to use for an image that does not use a palette.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Kind {
    is_predicted: bool,
    has_green: bool,
}

/// Estimates how many bits an image would need without a palette, and with one if it is given.
fn estimate(pixels: &[Rgba], width: usize, palette: Option<&Palette>) -> ((f32, Kind), f32) {
    /// How many pixels to look at.
    const SAMPLES: usize = 1 << 18;

    let height = pixels.len() / width;
    let step = (pixels.len() / SAMPLES).max(1);
    let mut channels = vec![[[0_u32; 256]; 4]; 4];
    let mut indices = [0; 256];
    for y in (0..height).step_by(step) {
        let row = &pixels[y * width..][..width];
        let above = &pixels[y.saturating_sub(1) * width..][..width];
        let mut left = above[0];
        for (&pixel, &above) in row.iter().zip(above) {
            // These are most likely going to be a part of a match no matter what is used
            if pixel != left && (pixel != above || y == 0) {
                let difference = subtract(pixel, left);
                let values = [
                    pixel,
                    subtract_green(pixel),
                    difference,
                    subtract_green(difference),
                ];
                for (channels, values) in channels.iter_mut().zip(values) {
                    for (channel, value) in channels.iter_mut().zip(values) {
                        channel[value as usize] += 1;
                    }
                }
                if let Some(palette) = palette {
                    indices[palette.find(pixel) as usize] += 1;
                }
            }
            left = pixel;
        }
    }
    let costs = channels.iter().map(|channels| {
        let bits = channels.iter().map(|channel| entropy(channel));
        bits.sum::<f32>() * step as f32
    });
    let kinds = [(false, false), (false, true), (true, false), (true, true)];
    let best = costs
        .zip(kinds)
        .map(|(cost, (is_predicted, has_green))| {
            let kind = Kind {
                is_predicted,
                has_green,
            };
            (cost, kind)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap();
    (best, entropy(&indices) * step as f32)
}

fn write_stream(
    writer: BitWriter,
    pixels: &[Rgba],
    width: usize,
    height: usize,
    effort: f32,
) -> Vec<u8> {
    debug_assert!(pixels.len() == width * height && !pixels.is_empty());
    if effort < MIN_EFFORT {
        let (data, channels) = (pixels.as_flattened(), 4);
        return fast::write(
            writer,
            fast::Image {
                data,
                channels,
                width,
            },
        );
    }
    let mut options = Options::new(effort);
    // Colors that only have a single channel do not take up any more space than their index in the cache
    options.has_cache &= pixels
        .iter()
        .any(|&[r, _, b, a]| [r, b, a] != [pixels[0][0], pixels[0][2], pixels[0][3]]);
    let palette = Palette::new(pixels);
    if let Some(palette) = palette.as_ref().filter(|palette| palette.len() == 1) {
        return write_paletted(writer, pixels, width, palette, &options);
    }
    let ((cost, kind), palette_cost) = estimate(pixels, width, palette.as_ref());
    let Some(palette) = palette else {
        return write_transformed(writer, pixels, width, height, kind, &options);
    };

    // It is hard to tell which one is better without trying both if they are similar
    let palette_cost = palette_cost + palette.len() as f32 * 8.0;
    let can_try = options.passes > 0;
    let try_palette =
        palette.len() <= 16 || palette_cost < cost * if options.passes > 1 { 2.0 } else { 1.0 };
    let try_colors = !try_palette || can_try && options.passes > 1 && cost < palette_cost * 1.5;
    let first =
        try_palette.then(|| write_paletted(writer.clone(), pixels, width, &palette, &options));
    let second =
        try_colors.then(|| write_transformed(writer, pixels, width, height, kind, &options));
    match (first, second) {
        (Some(first), Some(second)) if first.len() <= second.len() => first,
        (Some(first), None) => first,
        (_, second) => second.unwrap_or_default(),
    }
}

fn write_paletted(
    mut writer: BitWriter,
    pixels: &[Rgba],
    width: usize,
    palette: &Palette,
    options: &Options,
) -> Vec<u8> {
    writer.write(1 | 3 << 1, 3);
    writer.write(palette.len() as u64 - 1, 8);
    let differences = palette.differences();
    write_pixels(&mut writer, &differences, palette.len(), None, options);
    writer.write(0, 1);

    let (packed, width) = palette.pack(pixels, width);
    // Every pixel is worth more if there are multiple of them in one
    let options = Options {
        // This almost never makes a large difference for these
        has_cache: options.passes > 1,
        ..*options
    };
    write_pixels(&mut writer, &packed, width, Some(4), &options);
    writer.finish()
}

fn write_transformed(
    mut writer: BitWriter,
    pixels: &[Rgba],
    width: usize,
    height: usize,
    kind: Kind,
    options: &Options,
) -> Vec<u8> {
    let mut pixels = std::borrow::Cow::Borrowed(pixels);
    if kind.has_green {
        writer.write(1 | 2 << 1, 3);
        pixels = pixels.iter().map(|&pixel| subtract_green(pixel)).collect();
    }
    if kind.is_predicted {
        let bits = options.transform_bits;
        let (modes, differences) = transform::predict(&pixels, width, bits, options.is_exact);
        writer.write(1, 3);
        writer.write(u64::from(bits) - 2, 3);
        let blocks_per_row = width.div_ceil(1 << bits);
        write_pixels(&mut writer, &modes, blocks_per_row, None, options);
        pixels = differences.into();
        if options.has_color_transform {
            let blocks = transform::change_colors(pixels.to_mut(), width, bits);
            if let Some(blocks) = blocks {
                writer.write(1 | 1 << 1, 3);
                writer.write(u64::from(bits) - 2, 3);
                write_pixels(&mut writer, &blocks, blocks_per_row, None, options);
            }
        }
    }
    writer.write(0, 1);
    debug_assert_eq!(pixels.len(), width * height);
    write_pixels(&mut writer, &pixels, width, Some(3), options);
    writer.finish()
}

#[inline(always)]
const fn subtract(a: Rgba, b: Rgba) -> Rgba {
    let (a, b) = (u32::from_le_bytes(a), u32::from_le_bytes(b));
    // Setting the highest bit of each byte makes sure that nothing is taken from the next one
    let difference = (a | 0x8080_8080) - (b & 0x7F7F_7F7F);
    (difference ^ (a ^ !b) & 0x8080_8080).to_le_bytes()
}

#[inline(always)]
const fn subtract_green(pixel: Rgba) -> Rgba {
    let green = u32::from_le_bytes(pixel) >> 8 & 0xFF;
    subtract(pixel, (green | green << 16).to_le_bytes())
}

/// Decides which size of the color cache results in the smallest image, where 0 is not to use one.
///
/// The best way to split an image into tokens is very different if there is one, so the only way to find out
/// is to try some of them. The groups are ones that were found without it.
fn find_cache_bits(
    pixels: &[Rgba],
    width: usize,
    matches: &Matches,
    block_bits: Option<u32>,
    groups: &Groups,
) -> u32 {
    /// About how many pixels to look at.
    const SAMPLES: usize = 1 << 16;

    // A part of the image is enough if it is large. It has to consist of entire blocks.
    let height = pixels.len() / width;
    let size = 1 << block_bits.unwrap_or(0);
    let rows = (SAMPLES / width).next_multiple_of(size).max(size);
    let first_row = height.saturating_sub(rows) / 2 / size * size;
    let range = first_row * width..(first_row + rows).min(height) * width;
    let scale = pixels.len() as f32 / range.len() as f32;
    let matches = matches.slice(range.clone());
    let pixels = &pixels[range];
    let no_hits = find_cached(pixels, 0);
    let first = parse(
        pixels,
        width,
        matches,
        &no_hits,
        groups,
        first_row,
        &groups.costs(true),
    );
    let is_literal = |token: &&Token| !matches!(token, Token::Copy { .. });
    if first.iter().filter(is_literal).count() < (pixels.len() / 16).max(64) {
        return 0;
    }

    let mut best = (f32::MAX, 0);
    for bits in [0, 2, 8] {
        let hits = find_cached(pixels, bits);
        let mut tokens = first.clone();
        matches::replace_cached(&mut tokens, &hits);
        let groups = Groups::new(pixels, width, &tokens, bits, block_bits, false);
        let costs = groups.costs(false);
        let tokens = parse(pixels, width, matches, &hits, &groups, 0, &costs);
        let groups = Groups::new(pixels, width, &tokens, bits, block_bits, false);
        let extra_bits = tokens.iter().map(|token| token.extra_bits()).sum::<u32>();
        let costs = groups.histograms.iter().map(|histogram| {
            let (values, header) = histogram.costs();
            values * scale + header
        });
        let cost = costs.sum::<f32>() + extra_bits as f32 * scale;
        if cost < best.0 {
            best = (cost, bits);
        }
    }
    best.1
}

const NOT_CACHED: u16 = u16::MAX;

/// Returns the index in the color cache for each pixel that can be found there. This does not depend on how
/// the pixels before it are stored.
fn find_cached(pixels: &[Rgba], bits: u32) -> Vec<u16> {
    if bits == 0 {
        return vec![NOT_CACHED; pixels.len()];
    }
    let mut colors = vec![[0; 4]; 1 << bits];
    let mut hits = Vec::with_capacity(pixels.len());
    hits.extend(pixels.iter().map(|&pixel| {
        let index = hash_color(pixel, bits);
        if std::mem::replace(&mut colors[index], pixel) == pixel {
            index as u16
        } else {
            NOT_CACHED
        }
    }));
    hits
}

/// Writes pixels after all transforms were applied.
///
/// If this is the actual image, different blocks of at least the given size can use different codes. Images
/// that only describe how to decode that one do not support this.
fn write_pixels(
    writer: &mut BitWriter,
    pixels: &[Rgba],
    width: usize,
    block_bits: Option<u32>,
    options: &Options,
) {
    /// How many blocks there can be, as storing and combining them takes up space and time.
    const MAX_BLOCKS: usize = 2600;

    let height = pixels.len() / width;
    let is_main = block_bits.is_some();
    let block_bits = if is_main {
        let get_count = |bits: u32| width.div_ceil(1 << bits) * height.div_ceil(1 << bits);
        let mut bits = block_bits.unwrap_or(2);
        while bits < 9 && get_count(bits) > MAX_BLOCKS {
            bits += 1;
        }
        Some(bits)
    } else {
        None
    };
    let mut tokens = find_runs(pixels, width);
    // There is nothing to improve if this already is a single match, or as many as its size requires
    let is_done = tokens.len() <= pixels.len().div_ceil(matches::MAX_LEN) + 1;
    let passes = if is_done { 0 } else { options.passes };
    let block_bits = block_bits.filter(|_| !is_done);
    let mut cache_bits = 0;
    let mut hits = Vec::new();
    let mut groups = Groups::new(pixels, width, &tokens, cache_bits, block_bits, passes > 0);
    if passes > 0 {
        let matches = Matches::new(pixels, width, options.depth);
        if options.has_cache {
            cache_bits = find_cache_bits(pixels, width, &matches, block_bits, &groups);
        }
        hits = find_cached(pixels, cache_bits);
        if cache_bits > 0 {
            matches::replace_cached(&mut tokens, &hits);
            groups = Groups::new(pixels, width, &tokens, cache_bits, block_bits, true);
        }
        for pass in 0..passes {
            let costs = groups.costs(pass == 0);
            tokens = parse(
                pixels,
                width,
                matches.slice(0..pixels.len()),
                &hits,
                &groups,
                0,
                &costs,
            );
            groups = Groups::new(pixels, width, &tokens, cache_bits, block_bits, false);
        }
    }
    drop(hits);

    if cache_bits > 0 {
        writer.write(1 | u64::from(cache_bits) << 1, 5);
    } else {
        writer.write(0, 1);
    }
    if is_main {
        let has_multiple = groups.histograms.len() > 1;
        writer.write(u64::from(has_multiple), 1);
        if let Some(bits) = block_bits.filter(|_| has_multiple) {
            writer.write(u64::from(bits - 2), 3);
            let blocks = groups.blocks.iter().map(|&group| [0, group, 0, 255]);
            let blocks = blocks.collect::<Vec<_>>();
            write_pixels(writer, &blocks, width.div_ceil(1 << bits), None, options);
        }
    }
    groups.write(writer, pixels, width, &tokens);
}

#[cfg(test)]
mod tests {
    use super::{encode, encode_stream, Rgba};
    use crate::codec::{bits::BitReader, webp::lossless};

    /// At least one for everything that is done differently.
    const EFFORTS: [f32; 7] = [0.0, 10.0, 30.0, 60.0, 75.0, 85.0, 100.0];

    fn check(pixels: &[Rgba], width: usize) {
        let height = pixels.len() / width;
        let opaque = pixels.iter().flat_map(|p| [p[0], p[1], p[2]]);
        let opaque = opaque.collect::<Vec<_>>();
        for effort in EFFORTS {
            let name = format!("{width}x{height} with an effort of {effort}");
            let encoded = encode(pixels.as_flattened(), 4, width, height, effort);
            assert!(decode(&encoded, width, height) == pixels, "{name}");

            let encoded = encode(&opaque, 3, width, height, effort);
            let decoded = decode(&encoded, width, height);
            let expected = pixels.iter().map(|&[r, g, b, _]| [r, g, b, 255]);
            assert!(decoded.into_iter().eq(expected), "opaque {name}");
        }
    }

    fn decode(data: &[u8], width: usize, height: usize) -> Vec<Rgba> {
        let mut reader = BitReader::new(data);
        let info = lossless::read_header(&mut reader).unwrap();
        assert_eq!((info.width, info.height), (width, height));
        decode_stream(reader, width, height)
    }

    fn decode_stream(mut reader: BitReader<'_>, width: usize, height: usize) -> Vec<Rgba> {
        let layout = lossless::Layout::Rgba;
        let out = lossless::decode_stream(&mut reader, width, height, layout).unwrap();
        out.chunks_exact(4)
            .map(|pixel| pixel.try_into().unwrap())
            .collect()
    }

    /// Returns values that are different every time, but the same for every test run.
    fn random() -> impl FnMut() -> u32 {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u32
        }
    }

    #[test]
    fn test_single_color() {
        for (width, height) in [(1, 1), (1, 9), (9, 1), (300, 40)] {
            for pixel in [[0; 4], [1, 2, 3, 4], [255; 4]] {
                check(&vec![pixel; width * height], width);
            }
        }
    }

    #[test]
    fn test_noise() {
        let mut random = random();
        for (width, height) in [(1, 1), (1, 70), (70, 1), (2, 2), (33, 17), (300, 230)] {
            let pixels = (0..width * height).map(|_| random().to_le_bytes());
            check(&pixels.collect::<Vec<_>>(), width);
        }
    }

    #[test]
    fn test_palettes() {
        let mut random = random();
        for count in [2, 3, 4, 5, 16, 17, 255, 256, 257] {
            let colors = (0..count).map(|_| random().to_le_bytes());
            let colors = colors.collect::<Vec<_>>();
            // Every color has to be used at least once
            let mut pixels = colors.clone();
            pixels.extend((count..61 * 13).map(|_| colors[random() as usize % count]));
            check(&pixels, 61);
        }
    }

    #[test]
    fn test_smooth() {
        let get = |x: usize, y: usize| {
            let (r, g) = (x * 2 + y, x + y * 3);
            // The colors of transparent pixels have to stay the same as well
            let a = if (x / 20 + y / 20) % 2 == 0 { 0 } else { 255 };
            [(r / 4) as u8, (g / 4) as u8, ((r + g) / 8) as u8, a]
        };
        let pixels = (0..150 * 190).map(|i| get(i % 150, i / 150));
        check(&pixels.collect::<Vec<_>>(), 150);
    }

    #[test]
    fn test_repetitions() {
        let mut random = random();
        let mut pixels = vec![[0, 0, 0, 255]];
        while pixels.len() < 100 * 300 {
            let distance = random() as usize % pixels.len() + 1;
            for _ in 0..random() % 200 {
                pixels.push(pixels[pixels.len() - distance]);
            }
            pixels.push(random().to_le_bytes());
        }
        pixels.truncate(100 * 300);
        check(&pixels, 100);
    }

    #[test]
    fn test_largest_size() {
        let mut random = random();
        for (width, height) in [(16383, 2), (2, 16383)] {
            let pixels =
                (0..width * height).map(|i| [(i / 90) as u8, (random() % 3) as u8, 0, 255]);
            check(&pixels.collect::<Vec<_>>(), width);
        }
    }

    #[test]
    fn test_stream() {
        let mut random = random();
        let pixels = (0..80 * 60).map(|i| [0, (i / 80 * 4) as u8 | (random() % 4) as u8, 0, 255]);
        let pixels = pixels.collect::<Vec<_>>();
        for effort in EFFORTS {
            let encoded = encode_stream(&pixels, 80, 60, effort);
            let decoded = decode_stream(BitReader::new(&encoded), 80, 60);
            assert!(decoded == pixels, "an effort of {effort}");
        }
    }
}
