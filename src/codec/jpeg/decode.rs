use super::{
    dct::{inverse, inverse_average},
    huffman::{HuffmanTable, ScanReader},
    upsample::{combine_channels, double_width, mix_and_double, mix_rows},
    ZIGZAG,
};
use crate::codec::{simd::Ints, DecodeResult};

/// The layout of the pixels of a decoded image.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Color {
    Luma,
    /// Two bytes for each pixel, where the first one is the most significant.
    Luma16,
    Rgb,
}

#[derive(Debug)]
pub struct JpegImage {
    pub width: u32,
    pub height: u32,
    pub color: Color,
    pub data: Vec<u8>,
}

const END: &str = "unexpected end of JPEG";

/// Same as [`ZIGZAG`], but everything after the last coefficient leads to an index that is ignored.
const POSITIONS: [u8; 128] = {
    let mut positions = [64; 128];
    let mut i = 0;
    while i < 64 {
        positions[i] = ZIGZAG[i];
        i += 1;
    }
    positions
};

#[derive(Copy, Clone, PartialEq, Eq)]
enum Mode {
    Baseline,
    Progressive,
    Lossless,
}

/// How the components have to be converted.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Transform {
    None,
    Ycc,
    /// The values are inverted, which is what pretty much all software does.
    Cmyk,
    Ycck,
}

struct Component {
    id: u8,
    /// How many blocks there are in each direction for every group of blocks.
    h: usize,
    v: usize,
    quantization: usize,
    /// The actual size, without what is only there to fill up blocks.
    width: usize,
    height: usize,
    /// The amount of blocks including the ones that are only there to fill up groups.
    blocks_per_row: usize,
    block_rows: usize,
    /// The factors in the same order as they are stored, followed by zeros.
    factors: Option<Box<[i16; 128]>>,
    /// All coefficients, which are only stored if there are multiple scans.
    coefficients: Vec<i16>,
    /// The last two rows of groups, of which the second one is the current one.
    pixels: [Vec<u8>; 2],
    previous_dc: i32,
}

impl Component {
    const fn stride(&self) -> usize {
        self.blocks_per_row * 8
    }

    /// Returns a row of pixels, given the current row of groups.
    fn row(&self, y: usize, group_row: usize) -> &[u8] {
        let len = self.v * 8;
        let start = y % len * self.stride();
        &self.pixels[usize::from(y / len == group_row)][start..start + self.width]
    }
}

struct Frame {
    mode: Mode,
    precision: u8,
    width: usize,
    height: usize,
    h_max: usize,
    v_max: usize,
    groups_per_row: usize,
    group_rows: usize,
    components: Vec<Component>,
}

/// A component that is a part of a scan.
struct ScanComponent {
    index: usize,
    dc: usize,
    ac: usize,
}

/// What is needed to decode the blocks of a component.
struct Part<'a> {
    order: usize,
    h: usize,
    v: usize,
    stride: usize,
    factors: &'a [i16; 128],
    dc: &'a HuffmanTable,
    ac: &'a HuffmanTable,
    pixels: &'a mut [u8],
}

struct Scan {
    components: Vec<ScanComponent>,
    /// The first and last coefficient, or the predictor in lossless images.
    start: usize,
    end: usize,
    /// Which bit of the coefficients is refined, or 0 if this is the first scan.
    high: u32,
    low: u32,
}

#[derive(Default)]
struct Decoder<'a> {
    data: &'a [u8],
    position: usize,
    quantization: [Option<Box<[i16; 128]>>; 4],
    dc_tables: [Option<Box<HuffmanTable>>; 4],
    ac_tables: [Option<Box<HuffmanTable>>; 4],
    restart_interval: usize,
    is_jfif: bool,
    adobe_transform: Option<u8>,
}

pub fn decode_jpeg(data: &[u8]) -> DecodeResult<JpegImage> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return Err("invalid JPEG signature");
    }
    let mut decoder = Decoder {
        data,
        position: 2,
        ..Decoder::default()
    };
    decoder.decode()
}

impl<'a> Decoder<'a> {
    fn decode(&mut self) -> DecodeResult<JpegImage> {
        let mut frame = None;
        let mut has_scan = false;
        loop {
            // A missing end does not matter as long as there is an image
            let Some(marker) = self.next_marker() else {
                break;
            };
            if marker == 0xD9 {
                break;
            }
            if matches!(marker, 0x01 | 0xD0..=0xD8) {
                continue;
            }
            let segment = self.segment()?;
            match marker {
                0xDB => self.read_quantization(segment)?,
                0xC4 => self.read_huffman(segment)?,
                0xC0..=0xC3 => {
                    if frame.is_some() {
                        return Err("JPEG has multiple frames");
                    }
                    frame = Some(self.read_frame(marker, segment)?);
                }
                0xC5..=0xCF => return Err("this type of JPEG is not supported"),
                0xDD => {
                    let value = segment.first_chunk().ok_or(END)?;
                    self.restart_interval = u16::from_be_bytes(*value) as usize;
                }
                0xE0 if segment.starts_with(b"JFIF\0") => self.is_jfif = true,
                0xEE if segment.starts_with(b"Adobe") => {
                    self.adobe_transform = segment.get(11).copied();
                }
                0xDA => {
                    let frame = frame.as_mut().ok_or("JPEG has a scan without a frame")?;
                    let scan = read_scan(segment, frame)?;
                    if let Some(image) = self.decode_scan(frame, &scan, has_scan)? {
                        return Ok(image);
                    }
                    has_scan = true;
                }
                _ => (),
            }
        }
        match &mut frame {
            Some(frame) if has_scan => self.finish_frame(frame),
            _ => Err(END),
        }
    }

    /// Skips to the next marker and returns its type.
    fn next_marker(&mut self) -> Option<u8> {
        loop {
            let rest = self.data.get(self.position..)?;
            self.position += rest.iter().position(|&byte| byte == 0xFF)? + 1;
            match self.data.get(self.position)? {
                0x00 | 0xFF => (),
                &marker => {
                    self.position += 1;
                    return Some(marker);
                }
            }
        }
    }

    fn segment(&mut self) -> DecodeResult<&'a [u8]> {
        let rest = self.data.get(self.position..).ok_or(END)?;
        let len = u16::from_be_bytes(*rest.first_chunk().ok_or(END)?) as usize;
        self.position += len;
        rest.get(2..len).ok_or(END)
    }

    fn read_quantization(&mut self, mut segment: &[u8]) -> DecodeResult<()> {
        while let Some((&info, rest)) = segment.split_first() {
            let size = if info >> 4 == 0 { 1 } else { 2 };
            let values = rest.get(..64 * size).ok_or(END)?;
            let table = self
                .quantization
                .get_mut(info as usize & 15)
                .ok_or("invalid JPEG quantization table")?;

            let mut factors = Box::new([0; 128]);
            for (factor, value) in factors.iter_mut().zip(values.chunks_exact(size)) {
                *factor = match *value {
                    [high, low] => i16::from_be_bytes([high, low]),
                    _ => value[0] as i16,
                };
            }
            *table = Some(factors);
            segment = &rest[64 * size..];
        }
        Ok(())
    }

    fn read_huffman(&mut self, mut segment: &[u8]) -> DecodeResult<()> {
        while let Some((&info, rest)) = segment.split_first() {
            let (counts, rest) = rest.split_first_chunk().ok_or(END)?;
            let total = counts.iter().map(|&count| count as usize).sum();
            let symbols = rest.get(..total).ok_or(END)?;

            let is_dc = info >> 4 == 0;
            let tables = if is_dc {
                &mut self.dc_tables
            } else {
                &mut self.ac_tables
            };
            let table = tables
                .get_mut(info as usize & 15)
                .ok_or("invalid Huffman table")?;
            *table = Some(Box::new(HuffmanTable::new(counts, symbols, is_dc)?));
            segment = &rest[total..];
        }
        Ok(())
    }

    fn read_frame(&self, marker: u8, segment: &[u8]) -> DecodeResult<Frame> {
        let &[precision, h0, h1, w0, w1, count, ref components @ ..] = segment else {
            return Err(END);
        };
        let height = u16::from_be_bytes([h0, h1]) as usize;
        let width = u16::from_be_bytes([w0, w1]) as usize;
        if width == 0 || height == 0 {
            return Err("invalid JPEG dimensions");
        }
        let mode = match marker {
            0xC2 => Mode::Progressive,
            0xC3 => Mode::Lossless,
            _ => Mode::Baseline,
        };
        let is_supported = if mode == Mode::Lossless {
            precision == 8 && matches!(count, 1 | 3) || (2..=16).contains(&precision) && count == 1
        } else {
            precision == 8 && matches!(count, 1 | 3 | 4)
        };
        if !is_supported {
            return Err("this type of JPEG is not supported");
        }

        let mut components = components
            .chunks_exact(3)
            .take(count as usize)
            .map(|component| Component {
                id: component[0],
                h: component[1] as usize >> 4,
                v: component[1] as usize & 15,
                quantization: component[2] as usize,
                width: 0,
                height: 0,
                blocks_per_row: 0,
                block_rows: 0,
                factors: None,
                coefficients: Vec::new(),
                pixels: [Vec::new(), Vec::new()],
                previous_dc: 0,
            })
            .collect::<Vec<_>>();
        if components.len() < count as usize {
            return Err(END);
        }
        let is_valid = |component: &Component| {
            (1..=4).contains(&component.h)
                && (1..=4).contains(&component.v)
                && component.quantization < 4
        };
        if !components.iter().all(is_valid) {
            return Err("invalid JPEG component");
        }
        if let [component] = &mut components[..] {
            // There is nothing that this could be relative to
            (component.h, component.v) = (1, 1);
        }

        let h_max = components
            .iter()
            .map(|component| component.h)
            .max()
            .unwrap_or(1);
        let v_max = components
            .iter()
            .map(|component| component.v)
            .max()
            .unwrap_or(1);
        if mode == Mode::Lossless && (h_max, v_max) != (1, 1) {
            return Err("this type of JPEG is not supported");
        }
        let groups_per_row = width.div_ceil(h_max * 8);
        let group_rows = height.div_ceil(v_max * 8);
        let mut total = 0;
        for component in &mut components {
            component.width = (width * component.h).div_ceil(h_max);
            component.height = (height * component.v).div_ceil(v_max);
            component.blocks_per_row = groups_per_row * component.h;
            component.block_rows = group_rows * component.v;
            total += component.blocks_per_row * component.block_rows;
        }
        // Every block takes up at least one bit. Not checking for this would allow tiny files to use up lots of
        // memory by only claiming to be large.
        if total / 8 > self.data.len() {
            return Err(END);
        }

        Ok(Frame {
            mode,
            precision,
            width,
            height,
            h_max,
            v_max,
            groups_per_row,
            group_rows,
            components,
        })
    }

    /// Decodes a scan, and returns the image if there is nothing else that could be needed for it.
    fn decode_scan(
        &mut self,
        frame: &mut Frame,
        scan: &Scan,
        has_scan: bool,
    ) -> DecodeResult<Option<JpegImage>> {
        for component in &scan.components {
            let component = &mut frame.components[component.index];
            component.previous_dc = 0;
            if component.factors.is_none() && frame.mode != Mode::Lossless {
                // These can be replaced before the next scan
                component
                    .factors
                    .clone_from(&self.quantization[component.quantization]);
            }
        }

        let reader = ScanReader::new(self.data, self.position);
        let has_everything = scan.components.len() == frame.components.len();
        match frame.mode {
            Mode::Lossless => {
                if !has_everything {
                    return Err("this type of JPEG is not supported");
                }
                return self.decode_lossless(frame, scan, reader).map(Some);
            }
            Mode::Baseline if has_everything && !has_scan => {
                return decode_baseline(self, frame, scan, reader).map(Some);
            }
            _ => (),
        }

        for component in &scan.components {
            let component = &mut frame.components[component.index];
            if component.coefficients.is_empty() {
                let blocks = component.blocks_per_row * component.block_rows;
                component.coefficients = vec![0; blocks * 64];
            }
        }
        self.position = if frame.mode == Mode::Baseline {
            self.for_each_block(frame, scan, reader, |reader, component, block, tables| {
                let (dc, ac) = (tables.0.ok_or(NO_TABLE)?, tables.1.ok_or(NO_TABLE)?);
                let mut decoded = [0; 128];
                read_block(
                    reader,
                    dc,
                    ac,
                    &ONES,
                    &mut component.previous_dc,
                    &mut decoded,
                )?;
                component.coefficients[block * 64..][..64].copy_from_slice(&decoded[..64]);
                Ok(())
            })?
        } else {
            let mut skipped = 0;
            let mut remaining = self.restart_interval;
            self.for_each_block(frame, scan, reader, |reader, component, block, tables| {
                if self.restart_interval > 0 && scan.start > 0 {
                    if remaining == 0 {
                        (skipped, remaining) = (0, self.restart_interval);
                    }
                    remaining -= 1;
                }
                let start = block * 64;
                let block = (&mut component.coefficients[start..start + 64])
                    .try_into()
                    .unwrap();
                if scan.start > 0 {
                    let table = tables.1.ok_or(NO_TABLE)?;
                    return if scan.high == 0 {
                        read_first(reader, table, scan, &mut skipped, block)
                    } else {
                        read_refinement(reader, table, scan, &mut skipped, block)
                    };
                }
                if scan.high == 0 {
                    let table = tables.0.ok_or(NO_TABLE)?;
                    let previous = &mut component.previous_dc;
                    *previous = previous.wrapping_add(read_dc(reader, table)?);
                    block[0] = (*previous << scan.low) as i16;
                } else {
                    block[0] |= (reader.read(1) << scan.low) as i16;
                }
                Ok(())
            })?
        };
        Ok(None)
    }

    /// Calls the function with every block of a scan, given its component, index and tables. Returns the position
    /// after the scan.
    #[inline(always)]
    fn for_each_block(
        &self,
        frame: &mut Frame,
        scan: &Scan,
        mut reader: ScanReader<'_>,
        mut f: impl FnMut(
            &mut ScanReader<'_>,
            &mut Component,
            usize,
            (Option<&HuffmanTable>, Option<&HuffmanTable>),
        ) -> DecodeResult<()>,
    ) -> DecodeResult<usize> {
        // Blocks that are only there to fill up groups are missing if there is only a single component
        let (width, height) = match scan.components[..] {
            [ScanComponent { index, .. }] => {
                let component = &frame.components[index];
                (component.width.div_ceil(8), component.height.div_ceil(8))
            }
            _ => (frame.groups_per_row, frame.group_rows),
        };
        let mut remaining = self.restart_interval;
        for y in 0..height {
            for x in 0..width {
                if self.restart_interval > 0 {
                    if remaining == 0 {
                        reader = reader.restart()?;
                        for component in &mut frame.components {
                            component.previous_dc = 0;
                        }
                        remaining = self.restart_interval;
                    }
                    remaining -= 1;
                }
                for info in &scan.components {
                    let component = &mut frame.components[info.index];
                    let tables = (
                        self.dc_tables[info.dc].as_deref(),
                        self.ac_tables[info.ac].as_deref(),
                    );
                    if scan.components.len() == 1 {
                        f(
                            &mut reader,
                            component,
                            y * component.blocks_per_row + x,
                            tables,
                        )?;
                        continue;
                    }
                    for block in 0..component.h * component.v {
                        let block_x = x * component.h + block % component.h;
                        let block_y = y * component.v + block / component.h;
                        let index = block_y * component.blocks_per_row + block_x;
                        f(&mut reader, component, index, tables)?;
                    }
                }
            }
            if reader.is_exhausted() {
                return Err(END);
            }
        }
        Ok(reader.position)
    }

    /// Turns stored coefficients into an image.
    fn finish_frame(&self, frame: &mut Frame) -> DecodeResult<JpegImage> {
        let mut writer = PixelWriter::new(self, frame);
        let mut block = [0; 128];
        for y in 0..frame.group_rows {
            for component in &mut frame.components {
                if component.coefficients.is_empty() {
                    return Err("not all components of the JPEG have data");
                }
                let factors = component.factors.as_deref().ok_or(NO_TABLE)?;
                let mut ordered = [0; 64];
                for (&index, &factor) in ZIGZAG.iter().zip(factors) {
                    ordered[index as usize] = factor;
                }

                let stride = component.blocks_per_row * 8;
                let row_len = component.blocks_per_row * 64;
                for row in 0..component.v {
                    let start = (y * component.v + row) * row_len;
                    let blocks = component.coefficients[start..start + row_len].chunks_exact(64);
                    for (x, coefficients) in blocks.enumerate() {
                        let last = scale_block(coefficients, &ordered, &mut block);
                        let start = row * 8 * stride + x * 8;
                        write_block(&mut block, last, &mut component.pixels[1], start, stride);
                    }
                }
            }
            writer.write(frame, y);
        }
        Ok(writer.finish(frame))
    }

    fn decode_lossless(
        &self,
        frame: &Frame,
        scan: &Scan,
        mut reader: ScanReader<'_>,
    ) -> DecodeResult<JpegImage> {
        let count = scan.components.len();
        let row_len = frame.width * count;
        let initial = 1 << (frame.precision as u32).saturating_sub(scan.low + 1);

        let mut tables = Vec::with_capacity(count);
        for component in &scan.components {
            let table = self.dc_tables[component.dc].as_deref().ok_or(NO_TABLE)?;
            tables.push((table, component.index));
        }
        let mut values = vec![0_i32; row_len * frame.height];
        let mut remaining = self.restart_interval;
        for y in 0..frame.height {
            for x in 0..frame.width {
                let mut is_start = x == 0 && y == 0;
                if self.restart_interval > 0 {
                    if remaining == 0 {
                        reader = reader.restart()?;
                        remaining = self.restart_interval;
                        is_start = true;
                    }
                    remaining -= 1;
                }
                for &(table, channel) in &tables {
                    let i = y * row_len + x * count + channel;
                    let prediction = if is_start {
                        initial
                    } else if y == 0 {
                        values[i - count]
                    } else if x == 0 {
                        values[i - row_len]
                    } else {
                        let (a, b) = (values[i - count], values[i - row_len]);
                        let c = values[i - row_len - count];
                        match scan.start {
                            1 => a,
                            2 => b,
                            3 => c,
                            4 => a + b - c,
                            5 => a + ((b - c) >> 1),
                            6 => b + ((a - c) >> 1),
                            7 => (a + b) / 2,
                            _ => 0,
                        }
                    };
                    reader.refill();
                    let difference = match table.symbol(&mut reader)? {
                        16 => 32768,
                        size @ 0..=15 => {
                            reader.refill();
                            reader.take_signed(size)
                        }
                        _ => return Err("invalid Huffman code"),
                    };
                    values[i] = (prediction + difference) & 0xFFFF;
                }
            }
            if reader.is_exhausted() {
                return Err(END);
            }
        }

        let values = values.iter().map(|&value| (value << scan.low) as u16);
        let (color, data) = if frame.precision == 8 {
            let color = if count == 1 { Color::Luma } else { Color::Rgb };
            (color, values.map(|value| value as u8).collect())
        } else {
            (Color::Luma16, values.flat_map(u16::to_be_bytes).collect())
        };
        Ok(JpegImage {
            width: frame.width as u32,
            height: frame.height as u32,
            color,
            data,
        })
    }

    fn transform(&self, frame: &Frame) -> Transform {
        let ids = frame.components.iter().map(|component| component.id);
        match (&ids.collect::<Vec<_>>()[..], self.adobe_transform) {
            (&[_] | b"RGB", _) => Transform::None,
            (&[_, _, _, _], None | Some(0)) => Transform::Cmyk,
            (&[_, _, _, _], _) => Transform::Ycck,
            (&[1, 2, 3], _) => Transform::Ycc,
            (_, Some(0)) if !self.is_jfif => Transform::None,
            _ => Transform::Ycc,
        }
    }
}

const NO_TABLE: &str = "JPEG uses a table that does not exist";
const ONES: [i16; 128] = [1; 128];

fn read_scan(segment: &[u8], frame: &Frame) -> DecodeResult<Scan> {
    let (&count, rest) = segment.split_first().ok_or(END)?;
    let infos = rest.get(..count as usize * 2).ok_or(END)?;
    let &[start, end, precision, ..] = &rest[infos.len()..] else {
        return Err(END);
    };

    let mut components = Vec::<ScanComponent>::new();
    for info in infos.chunks_exact(2) {
        let index = frame
            .components
            .iter()
            .position(|component| component.id == info[0])
            .filter(|&index| components.iter().all(|other| other.index != index))
            .ok_or("invalid JPEG component")?;
        let (dc, ac) = (info[1] as usize >> 4, info[1] as usize & 15);
        if dc > 3 || ac > 3 {
            return Err(NO_TABLE);
        }
        components.push(ScanComponent { index, dc, ac });
    }

    let (start, end) = (start as usize, end as usize);
    let (high, low) = (precision as u32 >> 4, precision as u32 & 15);
    let is_valid = match frame.mode {
        Mode::Baseline => true,
        Mode::Lossless => start <= 7 && low < frame.precision as u32,
        // The first coefficient is separate from the others, which have to be from a single component
        Mode::Progressive => {
            start <= end
                && end < 64
                && low <= 13
                && (high == 0 || high == low + 1)
                && if start == 0 { end == 0 } else { count == 1 }
        }
    };
    if components.is_empty() || !is_valid {
        return Err("invalid JPEG scan");
    }
    Ok(Scan {
        components,
        start,
        end,
        high,
        low,
    })
}

multiversion! {
/// Decodes a scan that contains the entire image.
    fn decode_baseline(
    decoder: &Decoder<'_>,
        frame: &mut Frame,
        scan: &Scan,
        reader: ScanReader<'_>,
    ) -> DecodeResult<JpegImage> {
        let mut reader = reader;
        let mut writer = PixelWriter::new(decoder, frame);
        let mut block = [0; 128];
        let mut remaining = decoder.restart_interval;
        let mut previous = [0; 4];
        for y in 0..frame.group_rows {
            // Looking all of this up for every group would take longer than decoding most of them
            let mut parts = Vec::with_capacity(4);
            for (index, component) in frame.components.iter_mut().enumerate() {
                let order = scan.components.iter().position(|info| info.index == index);
                let order = order.ok_or(NO_TABLE)?;
                let info = &scan.components[order];
                parts.push(Part {
                    order,
                    h: component.h,
                    v: component.v,
                    stride: component.stride(),
                    factors: component.factors.as_deref().ok_or(NO_TABLE)?,
                    dc: decoder.dc_tables[info.dc].as_deref().ok_or(NO_TABLE)?,
                    ac: decoder.ac_tables[info.ac].as_deref().ok_or(NO_TABLE)?,
                    pixels: &mut component.pixels[1],
                });
            }
            parts.sort_by_key(|part| part.order);

            for x in 0..frame.groups_per_row {
                if decoder.restart_interval > 0 {
                    if remaining == 0 {
                        reader = reader.restart()?;
                        previous = [0; 4];
                        remaining = decoder.restart_interval;
                    }
                    remaining -= 1;
                }
                for (part, previous) in parts.iter_mut().zip(&mut previous) {
                    for block_y in 0..part.v {
                        for block_x in 0..part.h {
                            let last = read_block(
                                &mut reader,
                                part.dc,
                                part.ac,
                                part.factors,
                                previous,
                                &mut block,
                            )?;
                            let start = block_y * 8 * part.stride + (x * part.h + block_x) * 8;
                            write_block(&mut block, last, part.pixels, start, part.stride);
                        }
                    }
                }
            }
            if reader.is_exhausted() {
                return Err(END);
            }
            writer.write(frame, y);
        }
        Ok(writer.finish(frame))
    }
}

/// Reads how different the first coefficient is from the one of the previous block.
#[inline(always)]
fn read_dc(reader: &mut ScanReader<'_>, table: &HuffmanTable) -> DecodeResult<i32> {
    reader.refill_always();
    let coefficient = table.coefficient(reader);
    if coefficient.exists() {
        reader.consume(coefficient.len());
        return Ok(coefficient.value() as i32);
    }
    let size = table.symbol(reader)?;
    if size > 15 {
        return Err("invalid Huffman code");
    }
    Ok(reader.take_signed(size))
}

/// Reads a block, and returns the position of the last coefficient that is not zero. The block has to consist
/// of zeros before, except for everything after the first 64 values.
#[inline(always)]
fn read_block(
    reader: &mut ScanReader<'_>,
    dc: &HuffmanTable,
    ac: &HuffmanTable,
    factors: &[i16; 128],
    previous: &mut i32,
    block: &mut [i16; 128],
) -> DecodeResult<usize> {
    *previous = previous.wrapping_add(read_dc(reader, dc)?);
    block[0] = (*previous as i16).wrapping_mul(factors[0]);

    let (mut position, mut last) = (0, 0);
    while position < 63 {
        reader.refill();
        let coefficient = ac.coefficient(reader);
        let (value, advance) = if coefficient.exists() {
            reader.consume(coefficient.len());
            (coefficient.value(), coefficient.advance())
        } else {
            let symbol = ac.symbol(reader)?;
            match (symbol >> 4, symbol & 15) {
                (15, 0) => (0, 16),
                (_, 0) => break,
                (run, size) => (reader.take_signed(size) as i16, run as usize + 1),
            }
        };
        position += advance;
        // Everything after the last coefficient has a factor of 0, and a position that is ignored
        let index = position & 127;
        block[POSITIONS[index] as usize & 127] = value.wrapping_mul(factors[index]);
        if advance < 64 {
            last = position;
        }
    }
    Ok(last.min(63))
}

/// Reads the first bits of coefficients in a progressive image. `skipped` is how many of the next blocks do not
/// have any.
#[inline(always)]
fn read_first(
    reader: &mut ScanReader<'_>,
    table: &HuffmanTable,
    scan: &Scan,
    skipped: &mut u32,
    block: &mut [i16; 64],
) -> DecodeResult<()> {
    if *skipped > 0 {
        *skipped -= 1;
        return Ok(());
    }
    let mut position = scan.start;
    while position <= scan.end {
        reader.refill();
        let coefficient = table.coefficient(reader);
        let (value, advance) = if coefficient.exists() {
            reader.consume(coefficient.len());
            (coefficient.value(), coefficient.advance())
        } else {
            let symbol = table.symbol(reader)?;
            match (symbol >> 4, symbol & 15) {
                (15, 0) => (0, 16),
                (run, 0) => {
                    *skipped = (1 << run) - 1 + reader.take(run);
                    break;
                }
                (run, size) => (reader.take_signed(size) as i16, run as usize + 1),
            }
        };
        position += advance;
        if value != 0 {
            if position > 64 {
                return Err("JPEG has too many coefficients");
            }
            block[ZIGZAG[position - 1] as usize] = value << scan.low;
        }
    }
    Ok(())
}

/// Reads another bit of coefficients in a progressive image.
#[inline(always)]
fn read_refinement(
    reader: &mut ScanReader<'_>,
    table: &HuffmanTable,
    scan: &Scan,
    skipped: &mut u32,
    block: &mut [i16; 64],
) -> DecodeResult<()> {
    let bit = 1_i16 << scan.low;
    let refine = |reader: &mut ScanReader<'_>, value: &mut i16| {
        if reader.read(1) == 1 && *value & bit == 0 {
            *value = value.wrapping_add(if *value > 0 { bit } else { -bit });
        }
    };

    let mut position = scan.start;
    if *skipped == 0 {
        while position <= scan.end {
            reader.refill();
            let symbol = table.symbol(reader)?;
            let (mut run, size) = (symbol >> 4, symbol & 15);
            let mut value = 0;
            match (run, size) {
                (15, 0) => (),
                (_, 0) => {
                    *skipped = (1 << run) + reader.take(run);
                    break;
                }
                (_, 1) => value = if reader.take(1) == 1 { bit } else { -bit },
                _ => return Err("invalid Huffman code"),
            }
            // Only the coefficients that are still zero are counted, all others are refined
            while position <= scan.end {
                let coefficient = &mut block[ZIGZAG[position] as usize];
                position += 1;
                if *coefficient != 0 {
                    refine(reader, coefficient);
                } else if run == 0 {
                    *coefficient = value;
                    break;
                } else {
                    run -= 1;
                }
            }
        }
    }
    if *skipped > 0 {
        for position in position..=scan.end {
            let coefficient = &mut block[ZIGZAG[position] as usize];
            if *coefficient != 0 {
                refine(reader, coefficient);
            }
        }
        *skipped -= 1;
    }
    Ok(())
}

/// Multiplies stored coefficients by their factors, and returns a position that all of them are before.
fn scale_block(coefficients: &[i16], factors: &[i16; 64], block: &mut [i16; 128]) -> usize {
    let mut others = 0;
    let mut outside = 0;
    for y in 0..8 {
        for x in 0..8 {
            let value = coefficients[y * 8 + x];
            block[y * 8 + x] = value.wrapping_mul(factors[y * 8 + x]);
            others |= if y == 0 && x == 0 { 0 } else { value };
            outside |= if y < 4 && x < 4 { 0 } else { value };
        }
    }
    match (others, outside) {
        (0, _) => 0,
        (_, 0) => LAST_IN_CORNER,
        _ => 63,
    }
}

/// Everything up to this position is in the first 4 rows and columns.
const LAST_IN_CORNER: usize = 9;

/// Transforms a block and writes it to the pixels, which resets it for the next one.
#[inline(always)]
fn write_block(
    block: &mut [i16; 128],
    last: usize,
    pixels: &mut [u8],
    start: usize,
    stride: usize,
) {
    let pixels = &mut pixels[start..start + stride * 7 + 8];
    let mut write = |y: usize, row: [u8; 8]| {
        debug_assert!(y < 8);
        // SAFETY: the slice is large enough for 8 rows, which would be slow to check for each one of them
        unsafe {
            pixels
                .as_mut_ptr()
                .add(y * stride)
                .cast::<[u8; 8]>()
                .write(row);
        }
    };

    if last == 0 {
        let row = [inverse_average(block[0]); 8];
        block[0] = 0;
        for y in 0..8 {
            write(y, row);
        }
        return;
    }

    let rows = std::array::from_fn(|y| Ints::new(block[y * 8..].first_chunk().unwrap()));
    let rows = if last <= LAST_IN_CORNER {
        inverse::<true>(rows)
    } else {
        inverse::<false>(rows)
    };
    block[..64].fill(0);
    for (y, row) in rows.into_iter().enumerate() {
        write(y, row.to_array());
    }
}

/// Turns rows of the components into the final image.
struct PixelWriter {
    transform: Transform,
    out: Vec<u8>,
    /// How many rows were written.
    rows: usize,
    scaled: [Vec<u8>; 4],
    sums: Vec<u16>,
}

impl PixelWriter {
    fn new(decoder: &Decoder<'_>, frame: &mut Frame) -> Self {
        for component in &mut frame.components {
            let len = component.stride() * component.v * 8;
            component.pixels = [vec![0; len], vec![0; len]];
        }
        let channels = if frame.components.len() == 1 { 1 } else { 3 };
        Self {
            transform: decoder.transform(frame),
            out: vec![0; frame.width * frame.height * channels],
            rows: 0,
            // There is space for what is added to rows with an odd width
            scaled: std::array::from_fn(|_| vec![0; frame.width + 16]),
            sums: vec![0; frame.width + 16],
        }
    }

    /// Writes as many rows as possible after a row of groups is finished.
    fn write(&mut self, frame: &mut Frame, group_row: usize) {
        let available = (group_row + 1) * frame.v_max * 8;
        let end = if group_row + 1 == frame.group_rows {
            frame.height
        } else {
            // The last row is mixed with the next one if there are less rows of a component
            available - usize::from(frame.v_max == 2)
        };
        for y in self.rows..end {
            self.write_row(frame, y, group_row);
        }
        self.rows = end;
        for component in &mut frame.components {
            component.pixels.swap(0, 1);
        }
    }

    fn write_row(&mut self, frame: &Frame, y: usize, group_row: usize) {
        let width = frame.width;
        let Self {
            transform,
            out,
            scaled,
            sums,
            ..
        } = self;

        let mut channels: [&[u8]; 4] = [&[]; 4];
        for ((channel, component), scaled) in channels.iter_mut().zip(&frame.components).zip(scaled)
        {
            let is_double = |size: usize, max: usize| size * 2 == max;
            let (double_x, double_y) = (
                is_double(component.h, frame.h_max),
                is_double(component.v, frame.v_max) && frame.v_max == 2,
            );
            let near_y = y * component.v / frame.v_max;
            let near = component.row(near_y, group_row);
            if component.h == frame.h_max && !double_y {
                *channel = near;
                continue;
            }

            if double_y {
                let far_y = if y % 2 == 0 {
                    near_y.saturating_sub(1)
                } else {
                    (near_y + 1).min(component.height - 1)
                };
                let far = component.row(far_y, group_row);
                if double_x {
                    mix_and_double(near, far, sums, &mut scaled[..near.len() * 2]);
                    *channel = &scaled[..width];
                    continue;
                }
                if component.h == frame.h_max {
                    mix_rows(near, far, scaled);
                    *channel = &scaled[..width];
                    continue;
                }
            }
            if double_x {
                double_width(near, &mut scaled[..near.len() * 2]);
            } else {
                for (x, value) in scaled[..width].iter_mut().enumerate() {
                    *value = near[x * component.h / frame.h_max];
                }
            }
            *channel = &scaled[..width];
        }

        let [a, b, c, k] = channels;
        if frame.components.len() == 1 {
            out[y * width..(y + 1) * width].copy_from_slice(a);
            return;
        }
        let out = &mut out[y * width * 3..(y + 1) * width * 3];
        match transform {
            Transform::None | Transform::Cmyk => combine_channels::<false>([a, b, c], out),
            Transform::Ycc | Transform::Ycck => combine_channels::<true>([a, b, c], out),
        }
        if frame.components.len() == 4 {
            let flip = if *transform == Transform::Ycck {
                255
            } else {
                0
            };
            for (pixel, &k) in out.chunks_exact_mut(3).zip(k) {
                for value in pixel {
                    let product = (*value ^ flip) as u32 * k as u32;
                    *value = ((product + 127) / 255) as u8;
                }
            }
        }
    }

    fn finish(self, frame: &Frame) -> JpegImage {
        JpegImage {
            width: frame.width as u32,
            height: frame.height as u32,
            color: if frame.components.len() == 1 {
                Color::Luma
            } else {
                Color::Rgb
            },
            data: self.out,
        }
    }
}
