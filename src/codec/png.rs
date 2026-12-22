//! Reads and writes the PNG format, including animations.

use super::{
    checksum::crc32,
    deflate::{deflate_zlib, entropy, Level},
    inflate::inflate_zlib,
    simd::{Bytes16, Sum},
    unfilter::unfilter_rows,
    DecodeResult,
};
use std::borrow::Cow;

const SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

/// How the samples of a pixel are interpreted.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Color {
    Luma = 0,
    Rgb = 2,
    Indexed = 3,
    LumaA = 4,
    Rgba = 6,
}

impl Color {
    pub const fn channels(self) -> usize {
        match self {
            Self::Luma | Self::Indexed => 1,
            Self::LumaA => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }
}

/// The properties of an image that all of its frames have in common.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub color: Color,
    /// The amount of bits of each sample.
    pub depth: u8,
    pub interlaced: bool,
}

impl Header {
    const fn bits_per_pixel(self) -> usize {
        self.color.channels() * self.depth as usize
    }

    /// How far apart the bytes are that filters compare to each other.
    const fn filter_distance(self) -> usize {
        self.bits_per_pixel().div_ceil(8)
    }

    /// The amount of bytes in a row of the given width, without the type of the filter.
    fn row_len(self, width: u32) -> Option<usize> {
        (width as usize)
            .checked_mul(self.bits_per_pixel())
            .map(|bits| bits.div_ceil(8))
    }
}

/// The part of the canvas that is covered by a frame, and how it is displayed.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct FrameControl {
    pub width: u32,
    pub height: u32,
    pub x: u32,
    pub y: u32,
    pub delay: (u16, u16),
    /// `0` to keep the frame, `1` to clear it, or `2` to restore what was there before.
    pub dispose: u8,
}

struct Chunk<'a> {
    kind: [u8; 4],
    data: &'a [u8],
    is_valid: bool,
}

/// Decodes the frames of an image one by one.
pub struct PngReader<D> {
    data: D,
    position: usize,
    pub header: Header,
    pub palette: Option<Vec<u8>>,
    pub transparency: Option<Vec<u8>>,
    /// The amount of frames and repetitions of an animation.
    pub animation: Option<(u32, u32)>,
}

impl<D: AsRef<[u8]>> PngReader<D> {
    /// Reads everything before the first frame.
    pub fn new(data: D) -> DecodeResult<Self> {
        let bytes = data.as_ref();
        if !bytes.starts_with(&SIGNATURE) {
            return Err("invalid PNG signature");
        }
        let mut position = SIGNATURE.len();
        let first = read_chunk(bytes, &mut position)?;
        if &first.kind != b"IHDR" || !first.is_valid {
            return Err("invalid PNG header");
        }
        let header = parse_header(first.data)?;

        let mut reader = Self {
            position,
            header,
            palette: None,
            transparency: None,
            animation: None,
            data,
        };
        loop {
            let start = reader.position;
            let chunk = read_chunk(reader.data.as_ref(), &mut reader.position)?;
            match &chunk.kind {
                b"IDAT" | b"fcTL" => {
                    reader.position = start;
                    break;
                }
                b"IEND" => return Err("PNG does not have any image data"),
                b"PLTE" => {
                    if !chunk.is_valid || chunk.data.len() % 3 != 0 || chunk.data.len() > 768 {
                        return Err("invalid PNG palette");
                    }
                    reader.palette = Some(chunk.data.to_vec());
                }
                b"tRNS" if chunk.is_valid => reader.transparency = Some(chunk.data.to_vec()),
                b"acTL" if chunk.is_valid && chunk.data.len() == 8 => {
                    let count = read_u32(chunk.data, 0);
                    if count > 0 {
                        reader.animation = Some((count, read_u32(chunk.data, 4)));
                    }
                }
                kind => check_unknown(*kind)?,
            }
        }
        if header.color == Color::Indexed && reader.palette.is_none() {
            return Err("PNG does not have a palette");
        }
        Ok(reader)
    }

    /// Decodes the image that is shown by software without support for animations.
    ///
    /// Every sample of the result takes up a byte, or two of them if the depth is 16.
    pub fn read_image(&mut self) -> DecodeResult<Vec<u8>> {
        let Header { width, height, .. } = self.header;
        let parts = loop {
            let chunk = read_chunk(self.data.as_ref(), &mut self.position)?;
            match &chunk.kind {
                b"IDAT" => {
                    break read_parts(self.data.as_ref(), &mut self.position, &chunk, *b"IDAT")?
                }
                b"IEND" => return Err("PNG does not have any image data"),
                kind => check_unknown(*kind)?,
            }
        };
        decode_image(&parts, self.header, width, height)
    }

    /// Decodes the next frame of an animation.
    pub fn read_frame(&mut self) -> DecodeResult<(FrameControl, Vec<u8>)> {
        let mut control = None;
        loop {
            let chunk = read_chunk(self.data.as_ref(), &mut self.position)?;
            let kind = chunk.kind;
            match &kind {
                b"fcTL" => control = Some(parse_frame_control(&chunk, self.header)?),
                b"IDAT" | b"fdAT" => {
                    let parts = read_parts(self.data.as_ref(), &mut self.position, &chunk, kind)?;
                    // The first image does not have to be a part of the animation
                    if let Some(control) = control {
                        let data =
                            decode_image(&parts, self.header, control.width, control.height)?;
                        return Ok((control, data));
                    }
                }
                b"IEND" => return Err("PNG has less frames than expected"),
                kind => check_unknown(*kind)?,
            }
        }
    }
}

fn read_u32(data: &[u8], position: usize) -> u32 {
    u32::from_be_bytes(*data[position..].first_chunk().unwrap())
}

fn read_chunk<'a>(data: &'a [u8], position: &mut usize) -> DecodeResult<Chunk<'a>> {
    const END: &str = "unexpected end of PNG";

    let rest = data.get(*position..).ok_or(END)?;
    let (len, rest) = rest.split_first_chunk().ok_or(END)?;
    let len = u32::from_be_bytes(*len) as usize;
    let end = len.checked_add(4).ok_or(END)?;
    let checked = rest.get(..end).ok_or(END)?;
    let checksum = rest.get(end..end + 4).ok_or(END)?;

    *position += end + 8;
    Ok(Chunk {
        kind: *checked.first_chunk().unwrap(),
        data: &checked[4..],
        is_valid: checksum == crc32(0, checked).to_be_bytes(),
    })
}

/// Reads all consecutive chunks of the same type, which are the parts of a single stream.
fn read_parts<'a>(
    data: &'a [u8],
    position: &mut usize,
    first: &Chunk<'a>,
    kind: [u8; 4],
) -> DecodeResult<Cow<'a, [u8]>> {
    let part = |chunk: &Chunk<'a>| {
        if !chunk.is_valid {
            return Err("invalid checksum of PNG chunk");
        }
        // These chunks are the same, except for having a number at the start
        let skipped = if &kind == b"fdAT" { 4 } else { 0 };
        chunk.data.get(skipped..).ok_or("invalid PNG frame data")
    };

    let mut parts = Cow::Borrowed(part(first)?);
    loop {
        let mut next = *position;
        // The end of the file could be missing, which does not matter unless there is something else to read
        match read_chunk(data, &mut next) {
            Ok(chunk) if chunk.kind == kind => {
                parts.to_mut().extend_from_slice(part(&chunk)?);
                *position = next;
            }
            _ => return Ok(parts),
        }
    }
}

const fn check_unknown(kind: [u8; 4]) -> DecodeResult<()> {
    match &kind {
        b"IDAT" | b"PLTE" => Ok(()),
        // The case of the first letter is whether decoders need to know about the chunk
        [b'A'..=b'Z', ..] => Err("unknown PNG chunk"),
        _ => Ok(()),
    }
}

fn parse_header(data: &[u8]) -> DecodeResult<Header> {
    let &[.., depth, color, compression, filter, interlaced] = data else {
        return Err("invalid PNG header");
    };
    if data.len() != 13 || compression != 0 || filter != 0 || interlaced > 1 {
        return Err("invalid PNG header");
    }
    let color = match (color, depth) {
        (0, 1 | 2 | 4 | 8 | 16) => Color::Luma,
        (2, 8 | 16) => Color::Rgb,
        (3, 1 | 2 | 4 | 8) => Color::Indexed,
        (4, 8 | 16) => Color::LumaA,
        (6, 8 | 16) => Color::Rgba,
        _ => return Err("invalid PNG color type"),
    };
    let (width, height) = (read_u32(data, 0), read_u32(data, 4));
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err("invalid PNG dimensions");
    }
    Ok(Header {
        width,
        height,
        color,
        depth,
        interlaced: interlaced == 1,
    })
}

fn parse_frame_control(chunk: &Chunk<'_>, header: Header) -> DecodeResult<FrameControl> {
    let data = chunk.data;
    if !chunk.is_valid || data.len() != 26 {
        return Err("invalid PNG frame");
    }
    let read_u16 = |position| u16::from_be_bytes([data[position], data[position + 1]]);
    let control = FrameControl {
        width: read_u32(data, 4),
        height: read_u32(data, 8),
        x: read_u32(data, 12),
        y: read_u32(data, 16),
        delay: (read_u16(20), read_u16(22)),
        dispose: data[24],
    };
    let fits = |offset: u32, len: u32, max: u32| {
        len > 0 && offset.checked_add(len).is_some_and(|end| end <= max)
    };
    if !fits(control.x, control.width, header.width)
        || !fits(control.y, control.height, header.height)
    {
        return Err("PNG frame is outside of the image");
    }
    Ok(control)
}

const TOO_LARGE: &str = "PNG is too large";

fn decode_image(data: &[u8], header: Header, width: u32, height: u32) -> DecodeResult<Vec<u8>> {
    if header.interlaced {
        return decode_interlaced(data, header, width, height);
    }

    let row_len = header.row_len(width).ok_or(TOO_LARGE)?;
    let mut out = inflate_rows(data, filtered_len(row_len, height)?)?;
    unfilter_rows(&mut out, header.filter_distance(), row_len)?;
    out.truncate(row_len * height as usize);
    if header.depth < 8 {
        out = unpack(&out, row_len, width as usize, header.depth);
    }
    Ok(out)
}

/// The size of an image including the type of the filter that each row starts with.
fn filtered_len(row_len: usize, height: u32) -> DecodeResult<usize> {
    row_len
        .checked_add(1)
        .and_then(|len| len.checked_mul(height as usize))
        .filter(|&len| isize::try_from(len).is_ok_and(|len| len < isize::MAX / 4))
        .ok_or(TOO_LARGE)
}

fn inflate_rows(data: &[u8], len: usize) -> DecodeResult<Vec<u8>> {
    /// The most bytes that a compressed byte can turn into, rounded up.
    const MAX_RATIO: usize = 1040;

    // Files can claim to be any size, so do not allocate anything if that cannot be true
    if len / MAX_RATIO > data.len() {
        return Err("unexpected end of PNG image data");
    }
    let rows = inflate_zlib(data, len)?;
    if rows.len() < len {
        return Err("unexpected end of PNG image data");
    }
    Ok(rows)
}

#[inline(always)]
const fn average(a: u8, b: u8) -> u8 {
    (a & b) + ((a ^ b) >> 1)
}

/// Splits samples that are smaller than a byte so that each one takes up an entire byte.
fn unpack(data: &[u8], row_len: usize, width: usize, depth: u8) -> Vec<u8> {
    let depth = depth as usize;
    let mask = (1 << depth) - 1;
    let mut out = Vec::with_capacity(data.len() / row_len * width);
    for row in data.chunks_exact(row_len) {
        let samples = row
            .iter()
            .flat_map(|byte| (0..8 / depth).map(move |i| byte >> (8 - depth - i * depth) & mask));
        out.extend(samples.take(width));
    }
    out
}

/// Decodes an image that is stored as multiple smaller ones, where each one adds more details.
fn decode_interlaced(
    data: &[u8],
    header: Header,
    width: u32,
    height: u32,
) -> DecodeResult<Vec<u8>> {
    /// The first column and row of each part, and how far apart they are.
    const PASSES: [(u32, u32, u32, u32); 7] = [
        (0, 0, 8, 8),
        (4, 0, 8, 8),
        (0, 4, 4, 8),
        (2, 0, 4, 4),
        (0, 2, 2, 4),
        (1, 0, 2, 2),
        (0, 1, 1, 2),
    ];

    let passes = PASSES.map(|(x, y, x_step, y_step)| {
        let size = |len: u32, start: u32, step| len.saturating_sub(start).div_ceil(step);
        (
            x,
            y,
            x_step,
            y_step,
            size(width, x, x_step),
            size(height, y, y_step),
        )
    });
    let passes = passes
        .iter()
        .filter(|(.., width, height)| *width > 0 && *height > 0);

    let mut total = 0_usize;
    for (.., width, height) in passes.clone() {
        let len = filtered_len(header.row_len(*width).ok_or(TOO_LARGE)?, *height)?;
        total = total.checked_add(len).ok_or(TOO_LARGE)?;
    }
    let mut filtered = inflate_rows(data, total)?;
    let mut filtered = &mut *filtered;

    let size = header.color.channels() * if header.depth == 16 { 2 } else { 1 };
    let len = (width as usize)
        .checked_mul(size)
        .and_then(|len| len.checked_mul(height as usize))
        .filter(|&len| isize::try_from(len).is_ok())
        .ok_or(TOO_LARGE)?;
    let mut out = vec![0; len];
    for &(x, y, x_step, y_step, pass_width, pass_height) in passes {
        let row_len = header.row_len(pass_width).ok_or(TOO_LARGE)?;
        let (pass, rest) = filtered.split_at_mut((row_len + 1) * pass_height as usize);
        filtered = rest;
        unfilter_rows(pass, header.filter_distance(), row_len)?;
        let mut pass = Cow::Borrowed(&pass[..row_len * pass_height as usize]);
        if header.depth < 8 {
            pass = Cow::Owned(unpack(&pass, row_len, pass_width as usize, header.depth));
        }

        let rows = out
            .chunks_exact_mut(width as usize * size)
            .skip(y as usize)
            .step_by(y_step as usize);
        for (source, row) in pass.chunks_exact(pass_width as usize * size).zip(rows) {
            let pixels = row
                .chunks_exact_mut(size)
                .skip(x as usize)
                .step_by(x_step as usize);
            for (source, pixel) in source.chunks_exact(size).zip(pixels) {
                pixel.copy_from_slice(source);
            }
        }
    }
    Ok(out)
}

/// The filter that is applied to rows before compressing them.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Filter {
    None,
    Sub,
    Up,
    Average,
    Paeth,
    /// Chooses the best one for each row.
    Adaptive,
}

/// Writes an image or animation.
pub struct PngWriter {
    header: Header,
    level: Level,
    filter: Filter,
    /// The number of the next chunk that belongs to an animation.
    sequence: u32,
    frames: u32,
}

impl PngWriter {
    /// Creates a writer, and writes everything before the first frame. `animation` is the amount of frames
    /// and repetitions of an animation.
    pub fn new(
        header: Header,
        palette: Option<(&[u8], Option<&[u8]>)>,
        animation: Option<(u32, u32)>,
        level: Level,
        filter: Filter,
        out: &mut Vec<u8>,
    ) -> Self {
        out.extend_from_slice(&SIGNATURE);
        write_chunk(out, *b"IHDR", |out| {
            out.extend_from_slice(&header.width.to_be_bytes());
            out.extend_from_slice(&header.height.to_be_bytes());
            out.extend_from_slice(&[
                header.depth,
                header.color as u8,
                0,
                0,
                u8::from(header.interlaced),
            ]);
        });
        if let Some((count, repetitions)) = animation {
            write_chunk(out, *b"acTL", |out| {
                out.extend_from_slice(&count.to_be_bytes());
                out.extend_from_slice(&repetitions.to_be_bytes());
            });
        }
        if let Some((colors, transparency)) = palette {
            write_chunk(out, *b"PLTE", |out| out.extend_from_slice(colors));
            if let Some(transparency) = transparency {
                write_chunk(out, *b"tRNS", |out| out.extend_from_slice(transparency));
            }
        }
        Self {
            header,
            level,
            filter,
            sequence: 0,
            frames: 0,
        }
    }

    /// Writes a frame. `control` must be present for animations, and only for those.
    pub fn write_frame(&mut self, data: &[u8], control: Option<FrameControl>, out: &mut Vec<u8>) {
        let width = control.map_or(self.header.width, |control| control.width);
        if let Some(control) = control {
            let sequence = self.next_sequence();
            write_chunk(out, *b"fcTL", |out| {
                for value in [
                    sequence,
                    control.width,
                    control.height,
                    control.x,
                    control.y,
                ] {
                    out.extend_from_slice(&value.to_be_bytes());
                }
                out.extend_from_slice(&control.delay.0.to_be_bytes());
                out.extend_from_slice(&control.delay.1.to_be_bytes());
                out.extend_from_slice(&[control.dispose, 0]);
            });
        }

        // The size was already checked when creating the image that this comes from
        let row_len = self.header.row_len(width).unwrap();
        let filtered = filter_image(
            data,
            row_len,
            self.header.filter_distance(),
            self.filter,
            matches!(self.level, Level::Matches { depth: 100.., .. }),
        );
        let is_first = self.frames == 0;
        let sequence = (!is_first).then(|| self.next_sequence());
        let level = self.level;
        write_chunk(out, if is_first { *b"IDAT" } else { *b"fdAT" }, |out| {
            if let Some(sequence) = sequence {
                out.extend_from_slice(&sequence.to_be_bytes());
            }
            *out = deflate_zlib(&filtered, level, std::mem::take(out));
        });
        self.frames += 1;
    }

    /// The amount of frames that were written.
    pub const fn frames(&self) -> u32 {
        self.frames
    }

    pub fn finish(out: &mut Vec<u8>) {
        write_chunk(out, *b"IEND", |_| ());
    }

    const fn next_sequence(&mut self) -> u32 {
        self.sequence += 1;
        self.sequence - 1
    }
}

fn write_chunk(out: &mut Vec<u8>, kind: [u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&kind);
    f(out);

    let len = (out.len() - start - 8) as u32;
    out[start..start + 4].copy_from_slice(&len.to_be_bytes());
    let checksum = crc32(0, &out[start + 4..]);
    out.extend_from_slice(&checksum.to_be_bytes());
}

fn filter_image(
    data: &[u8],
    row_len: usize,
    distance: usize,
    filter: Filter,
    is_thorough: bool,
) -> Vec<u8> {
    let height = data.len() / row_len;
    let mut out = vec![0; (row_len + 1) * height];
    let zeros = vec![0; row_len];
    let mut candidate = vec![0; if is_thorough { row_len } else { 0 }];

    let mut previous = &*zeros;
    for (source, row) in data
        .chunks_exact(row_len)
        .zip(out.chunks_exact_mut(row_len + 1))
    {
        let (kind, row) = row.split_first_mut().unwrap();
        if filter == Filter::Adaptive && source == previous {
            // The result only has zeros, which is what it was initialized with
            *kind = Filter::Up as u8;
            continue;
        }
        let filter = match filter {
            Filter::Adaptive if is_thorough => {
                best_filter(distance, previous, source, &mut candidate)
            }
            Filter::Adaptive => estimate_filter(distance, previous, source),
            _ => filter,
        };
        *kind = filter as u8;
        filter_row(filter, distance, previous, source, row);
        previous = source;
    }
    out
}

/// Returns the filter for which the result is the easiest to compress.
fn best_filter(distance: usize, previous: &[u8], source: &[u8], candidate: &mut [u8]) -> Filter {
    let mut best = (f32::INFINITY, Filter::None);
    for filter in [
        Filter::Up,
        Filter::Sub,
        Filter::Average,
        Filter::Paeth,
        Filter::None,
    ] {
        filter_row(filter, distance, previous, source, candidate);
        let cost = row_entropy(candidate);
        if cost < best.0 {
            best = (cost, filter);
        }
    }
    best.1
}

/// Returns the filter that results in the smallest values, which are usually easy to compress.
///
/// Only adding them up is a lot faster than applying each filter.
fn estimate_filter(distance: usize, previous: &[u8], source: &[u8]) -> Filter {
    const LANES: usize = 16;
    /// How many times the sums can be added to before they could overflow.
    const BLOCK: usize = 128;

    let split = distance.min(source.len());
    let len = (source.len() - split) / LANES * LANES;
    let load = |values: &[u8], start: usize| Bytes16::new(values[start..].first_chunk().unwrap());

    let mut up = 0_u32;
    for start in (0..len).step_by(BLOCK * LANES) {
        let mut sum = Sum::new();
        for i in (start..len.min(start + BLOCK * LANES)).step_by(LANES) {
            let value = load(source, i + split).sub(load(previous, i + split));
            sum = sum.add(value.magnitude());
        }
        up = up.saturating_add(sum.total());
    }
    // Other filters cannot be much better if almost everything is 0 already
    if up < len as u32 / 64 {
        return Filter::Up;
    }

    let mut costs = [up, 0, 0, 0];
    for start in (0..len).step_by(BLOCK * LANES) {
        let mut sums = [Sum::new(); 3];
        for i in (start..len.min(start + BLOCK * LANES)).step_by(LANES) {
            let (left, above_left) = (load(source, i), load(previous, i));
            let (source, above) = (load(source, i + split), load(previous, i + split));

            // This is the same as `paeth`
            let (to_left, to_above) = (above.abs_diff(above_left), left.abs_diff(above_left));
            let same_side = left
                .at_least(above_left)
                .abs_diff(above.at_least(above_left));
            let all = left.at_least(left);
            let to_above_left = same_side.select(to_left.abs_diff(to_above), all);
            let nearest = to_above_left.at_least(to_above).select(above, above_left);
            let is_left = to_above
                .at_least(to_left)
                .select(to_above_left.at_least(to_left), same_side.sub(same_side));
            let paeth = is_left.select(left, nearest);

            let values = [left, left.average(above), paeth];
            for (sum, value) in sums.iter_mut().zip(values) {
                *sum = sum.add(source.sub(value).magnitude());
            }
        }
        for (cost, sum) in costs[1..].iter_mut().zip(sums) {
            *cost = cost.saturating_add(sum.total());
        }
    }

    // The first one of these is chosen if there are multiple ones
    let filters = [Filter::Up, Filter::Sub, Filter::Average, Filter::Paeth];
    let best = (0..filters.len()).min_by_key(|&i| costs[i]);
    best.map_or(Filter::Up, |best| filters[best])
}

/// Calculates how many bits are needed to store the given bytes, without considering any repetitions.
///
/// This is a better estimate than the sum of all values, but takes longer.
fn row_entropy(row: &[u8]) -> f32 {
    let mut counts = [[0_u32; 256]; 4];
    let mut chunks = row.chunks_exact(4);
    for chunk in &mut chunks {
        for (counts, &byte) in counts.iter_mut().zip(chunk) {
            counts[byte as usize] += 1;
        }
    }
    for &byte in chunks.remainder() {
        counts[0][byte as usize] += 1;
    }
    let total: [u32; 256] = std::array::from_fn(|i| counts.iter().map(|counts| counts[i]).sum());
    entropy(&total)
}

fn filter_row(filter: Filter, distance: usize, previous: &[u8], source: &[u8], row: &mut [u8]) {
    let split = distance.min(source.len());
    // There is nothing on the left of the first pixel
    for (i, value) in row[..split].iter_mut().enumerate() {
        *value = source[i].wrapping_sub(match filter {
            Filter::None | Filter::Sub | Filter::Adaptive => 0,
            Filter::Up | Filter::Paeth => previous[i],
            Filter::Average => previous[i] / 2,
        });
    }

    let len = source.len() - split;
    let (left, above, above_left) = (&source[..len], &previous[split..], &previous[..len]);
    let (source, row) = (&source[split..], &mut row[split..]);
    let (source, row, above) = (&source[..len], &mut row[..len], &above[..len]);
    match filter {
        Filter::None | Filter::Adaptive => row.copy_from_slice(source),
        Filter::Sub => {
            for i in 0..len {
                row[i] = source[i].wrapping_sub(left[i]);
            }
        }
        Filter::Up => {
            for i in 0..len {
                row[i] = source[i].wrapping_sub(above[i]);
            }
        }
        Filter::Average => {
            for i in 0..len {
                row[i] = source[i].wrapping_sub(average(left[i], above[i]));
            }
        }
        Filter::Paeth => {
            for i in 0..len {
                row[i] = source[i].wrapping_sub(paeth(left[i], above[i], above_left[i]));
            }
        }
    }
}

/// Returns whichever value is the closest to `a + b - c`. This only uses bytes so that twice as many of them fit into vectors.
#[inline(always)]
const fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (to_a, to_b) = (b.abs_diff(c), a.abs_diff(c));
    // If `c` is not in between the others, both distances add up and the closest value can only be `a` or `b`
    let to_c = if (a >= c) == (b >= c) {
        u8::MAX
    } else {
        to_a.abs_diff(to_b)
    };
    let nearest = if to_b <= to_c { b } else { c };
    if to_a <= to_b && to_a <= to_c {
        a
    } else {
        nearest
    }
}

#[cfg(test)]
mod tests {
    use super::{super::unfilter, *};

    #[test]
    fn test_paeth() {
        for a in 0..=255 {
            for b in 0..=255 {
                for c in (0..=255).step_by(3) {
                    assert_eq!(unfilter::paeth(a, b, c), paeth(a, b, c), "{a} {b} {c}");
                }
            }
        }
    }

    struct Random(u32);

    impl Random {
        fn next(&mut self) -> usize {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 12) as usize
        }
    }

    const FORMATS: [(Color, &[u8]); 5] = [
        (Color::Luma, &[1, 2, 4, 8, 16]),
        (Color::Rgb, &[8, 16]),
        (Color::Indexed, &[1, 2, 4, 8]),
        (Color::LumaA, &[8, 16]),
        (Color::Rgba, &[8, 16]),
    ];

    /// Packs samples into rows, which are the ones of each pass if the image is interlaced.
    fn pack(header: Header, samples: &[u8]) -> Vec<(usize, Vec<u8>)> {
        const PASSES: [[usize; 4]; 7] = [
            [0, 0, 8, 8],
            [4, 0, 8, 8],
            [0, 4, 4, 8],
            [2, 0, 4, 4],
            [0, 2, 2, 4],
            [1, 0, 2, 2],
            [0, 1, 1, 2],
        ];
        let (width, height) = (header.width as usize, header.height as usize);
        let size = samples.len() / width / height;
        let mut parts = Vec::new();
        let passes = if header.interlaced {
            &PASSES[..]
        } else {
            &[[0, 0, 1, 1]]
        };
        for &[start_x, start_y, step_x, step_y] in passes {
            if start_x >= width {
                continue;
            }
            let (mut rows, mut row_len) = (Vec::new(), 1);
            for y in (start_y..height).step_by(step_y) {
                let row = (start_x..width)
                    .step_by(step_x)
                    .flat_map(|x| &samples[(y * width + x) * size..][..size])
                    .copied()
                    .collect::<Vec<_>>();
                let packed = if header.depth < 8 {
                    row.chunks(8 / header.depth as usize)
                        .map(|chunk| {
                            chunk.iter().enumerate().fold(0, |byte, (i, sample)| {
                                byte | sample << (8 - header.depth as usize * (i + 1))
                            })
                        })
                        .collect()
                } else {
                    row
                };
                row_len = packed.len();
                rows.extend(packed);
            }
            parts.push((row_len, rows));
        }
        parts
    }

    fn encode(header: Header, samples: &[u8], filter: Filter, level: Level) -> Vec<u8> {
        let palette = (0..768).map(|i| i as u8).collect::<Vec<_>>();
        let palette = &palette[..3 << header.depth.min(8)];
        let mut out = Vec::new();
        PngWriter::new(
            header,
            (header.color == Color::Indexed).then_some((palette, None)),
            None,
            level,
            filter,
            &mut out,
        );
        let filtered = pack(header, samples)
            .into_iter()
            .flat_map(|(len, rows)| {
                filter_image(&rows, len, header.filter_distance(), filter, false)
            })
            .collect::<Vec<_>>();
        write_chunk(&mut out, *b"IDAT", |out| {
            *out = deflate_zlib(&filtered, level, std::mem::take(out));
        });
        PngWriter::finish(&mut out);
        out
    }

    /// Calls the function with images of all formats and various sizes.
    fn for_each_image(mut f: impl FnMut(Header, &[u8], &[u8])) {
        let mut random = Random(1);
        for (color, depths) in FORMATS {
            for &depth in depths {
                for (width, height) in [(1, 1), (2, 3), (3, 9), (9, 5), (33, 17), (100, 31)] {
                    for interlaced in [false, true] {
                        let header = Header {
                            width,
                            height,
                            color,
                            depth,
                            interlaced,
                        };
                        let size = if depth == 16 { 2 } else { 1 };
                        let len = (width * height) as usize * color.channels() * size;
                        let max = (1 << depth.min(8)) - 1;
                        let samples = (0..len)
                            .map(|i| ((i / 7 + random.next() % 5) & max) as u8)
                            .collect::<Vec<_>>();
                        let filter = [
                            Filter::None,
                            Filter::Sub,
                            Filter::Up,
                            Filter::Average,
                            Filter::Paeth,
                            Filter::Adaptive,
                        ][random.next() % 6];
                        let level = [
                            Level::Stored,
                            Level::Fast,
                            Level::Matches {
                                depth: 8,
                                good_length: 32,
                            },
                        ][random.next() % 3];
                        f(header, &samples, &encode(header, &samples, filter, level));
                    }
                }
            }
        }
    }

    #[test]
    fn test_all_formats() {
        for_each_image(|header, samples, encoded| {
            let decoded = PngReader::new(encoded).unwrap().read_image().unwrap();
            assert!(decoded == samples, "{header:?}");

            let mut reader = png::Decoder::new(encoded).read_info().unwrap();
            let mut decoded = vec![0; reader.output_buffer_size()];
            reader.next_frame(&mut decoded).unwrap();
            let expected = Header {
                interlaced: false,
                ..header
            };
            assert!(decoded == pack(expected, samples)[0].1, "{header:?}");
        });
    }

    #[test]
    fn test_corrupted_files() {
        let mut random = Random(2);
        for_each_image(|_, _, encoded| {
            for _ in 0..20 {
                let mut corrupted = encoded.to_vec();
                for _ in 0..=random.next() % 4 {
                    let index = 8 + random.next() % (corrupted.len() - 8);
                    corrupted[index] = random.next() as u8;
                }
                if random.next() % 4 == 0 {
                    corrupted.truncate(random.next() % corrupted.len());
                }
                // Nothing would be decoded with invalid checksums
                let mut position = 8;
                while let Some(len) = corrupted.get(position..position + 4) {
                    let len = u32::from_be_bytes(len.try_into().unwrap()) as usize;
                    let end = position + 8 + len;
                    if end + 4 > corrupted.len() {
                        break;
                    }
                    let checksum = crc32(0, &corrupted[position + 4..end]).to_be_bytes();
                    corrupted[end..end + 4].copy_from_slice(&checksum);
                    position = end + 4;
                }
                if let Ok(mut reader) = PngReader::new(&corrupted) {
                    if reader.header.width.saturating_mul(reader.header.height) < 1 << 24 {
                        let _ = reader.read_image();
                    }
                }
            }
        });
    }
}
