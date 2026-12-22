use super::{lzw, DecodeResult};

const END: &str = "unexpected end of file";

/// A decoded frame, where every pixel is an index into its palette.
pub struct GifFrame {
    pub left: u16,
    pub top: u16,
    pub width: u16,
    pub height: u16,
    /// How long the frame is shown for, in hundredths of a second.
    pub delay: u16,
    /// How the frame is disposed, with the values that are used by the format.
    pub disposal: u8,
    pub transparent: Option<u8>,
    pub palette: Vec<[u8; 3]>,
    pub indices: Vec<u8>,
}

/// Reads the frames of a GIF.
pub struct GifReader {
    data: Vec<u8>,
    position: usize,
    palette: Option<Vec<[u8; 3]>>,
    /// How many times the animation should be repeated, where 0 is forever.
    pub repeat: Option<u16>,
}

/// What a graphics control extension says about the next frame.
#[derive(Default)]
struct Control {
    delay: u16,
    disposal: u8,
    transparent: Option<u8>,
}

impl GifReader {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        if !matches!(data.get(..6), Some(b"GIF87a" | b"GIF89a")) {
            return Err("missing GIF signature");
        }
        let mut reader = Self {
            data,
            position: 6,
            palette: None,
            repeat: None,
        };
        let [_, _, _, _, flags, _, _] = reader.read()?;
        reader.palette = reader.read_palette(flags)?;
        reader.find_repeat();
        Ok(reader)
    }

    fn read<const N: usize>(&mut self) -> DecodeResult<[u8; N]> {
        let bytes = self.data.get(self.position..).and_then(<[u8]>::first_chunk);
        self.position += N;
        bytes.copied().ok_or(END)
    }

    fn read_palette(&mut self, flags: u8) -> DecodeResult<Option<Vec<[u8; 3]>>> {
        if flags & 0x80 == 0 {
            return Ok(None);
        }
        let len = 3 * (2 << (flags & 7));
        let bytes = self.data[self.position..].get(..len).ok_or(END)?;
        self.position += len;
        Ok(Some(
            bytes.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        ))
    }

    /// Calls the function with every part of the data at the current position, and moves past it.
    fn for_each_block(&mut self, mut f: impl FnMut(&[u8])) -> DecodeResult<()> {
        loop {
            let len = *self.data.get(self.position).ok_or(END)? as usize;
            self.position += 1;
            if len == 0 {
                return Ok(());
            }
            f(self
                .data
                .get(self.position..self.position + len)
                .ok_or(END)?);
            self.position += len;
        }
    }

    /// Looks for how often to repeat in everything that comes before the first frame. Anything that is
    /// invalid is ignored here, as it causes an error when the first frame is read.
    fn find_repeat(&mut self) {
        let start = self.position;
        while let Ok([0x21, label]) = self.read() {
            let mut blocks = 0;
            let mut is_loop = label == 0xFF;
            let mut repeat = None;
            let result = self.for_each_block(|block| {
                match (blocks, block) {
                    (0, b"NETSCAPE2.0" | b"ANIMEXTS1.0") => (),
                    (0, _) => is_loop = false,
                    (_, &[1, a, b, ..]) if is_loop => repeat = Some(u16::from_le_bytes([a, b])),
                    _ => (),
                }
                blocks += 1;
            });
            if result.is_err() {
                break;
            }
            self.repeat = repeat.or(self.repeat);
        }
        self.position = start;
    }

    /// Reads the next frame, or returns `None` if there are no more of them.
    pub fn read_frame(&mut self) -> DecodeResult<Option<GifFrame>> {
        let mut control = Control::default();
        loop {
            // Files without the block that marks the end are common enough to support
            let Some(&kind) = self.data.get(self.position) else {
                return Ok(None);
            };
            match kind {
                0x21 => {
                    let [_, label] = self.read()?;
                    self.for_each_block(|block| {
                        if let (0xF9, &[flags, a, b, transparent, ..]) = (label, block) {
                            control = Control {
                                delay: u16::from_le_bytes([a, b]),
                                disposal: flags >> 2 & 7,
                                transparent: (flags & 1 != 0).then_some(transparent),
                            };
                        }
                    })?;
                }
                0x2C => {
                    self.position += 1;
                    return self.read_image(&control).map(Some);
                }
                // This is not moved past, so there are no frames after this either
                0x3B => return Ok(None),
                _ => return Err("unknown block"),
            }
        }
    }

    fn read_image(&mut self, control: &Control) -> DecodeResult<GifFrame> {
        let [l0, l1, t0, t1, w0, w1, h0, h1, flags] = self.read()?;
        let palette = match self.read_palette(flags)? {
            Some(palette) => palette,
            None => self.palette.clone().ok_or("missing palette")?,
        };
        let [min_code_size] = self.read()?;

        // Joining all blocks first is a lot faster than having to look for the end of them for every code
        let mut data = Vec::new();
        self.for_each_block(|block| data.extend_from_slice(block))?;
        let width = u16::from_le_bytes([w0, w1]);
        let height = u16::from_le_bytes([h0, h1]);
        let len = width as usize * height as usize;
        let mut indices = lzw::decode(data, min_code_size, len)?;
        if flags & 0x40 != 0 && len > 0 {
            indices = deinterlace(&indices, width as usize, height as usize);
        }

        Ok(GifFrame {
            left: u16::from_le_bytes([l0, l1]),
            top: u16::from_le_bytes([t0, t1]),
            width,
            height,
            delay: control.delay,
            disposal: control.disposal,
            transparent: control.transparent,
            palette,
            indices,
        })
    }
}

/// Puts rows into the order they are shown in.
fn deinterlace(indices: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0; indices.len()];
    let order = [(0, 8), (4, 8), (2, 4), (1, 2)]
        .into_iter()
        .flat_map(|(start, step)| (start..height).step_by(step));
    for (row, y) in indices.chunks_exact(width).zip(order) {
        out[y * width..][..width].copy_from_slice(row);
    }
    out
}

/// Adds everything that comes before the first frame.
pub fn write_header(out: &mut Vec<u8>, width: u16, height: u16, repeat: Option<u16>) {
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    // There is no palette for all of the frames
    out.extend_from_slice(&[0, 0, 0]);
    if let Some(repeat) = repeat {
        out.extend_from_slice(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01");
        out.extend_from_slice(&repeat.to_le_bytes());
        out.push(0);
    }
}

/// Adds a frame. The palette must have 1 to 256 colors.
pub fn write_frame(out: &mut Vec<u8>, frame: &GifFrame) {
    if frame.delay > 0 || frame.disposal > 0 || frame.transparent.is_some() {
        let flags = frame.disposal << 2 | frame.transparent.is_some() as u8;
        let [d0, d1] = frame.delay.to_le_bytes();
        let transparent = frame.transparent.unwrap_or(0);
        out.extend_from_slice(&[0x21, 0xF9, 4, flags, d0, d1, transparent, 0]);
    }

    out.push(0x2C);
    for value in [frame.left, frame.top, frame.width, frame.height] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    // Palettes can only have a power of two as their length
    let len = frame.palette.len().next_power_of_two().max(2);
    let bits = len.ilog2() as u8;
    out.push(0x80 | (bits - 1));
    out.extend(frame.palette.iter().flatten());
    out.resize(out.len() + (len - frame.palette.len()) * 3, 0);

    let min_code_size = bits.max(2);
    out.push(min_code_size);
    for block in lzw::encode(&frame.indices, min_code_size).chunks(255) {
        out.push(block.len() as u8);
        out.extend_from_slice(block);
    }
    out.push(0);
}

/// What comes after the last frame.
pub const TRAILER: u8 = 0x3B;

#[cfg(test)]
mod tests {
    use super::*;

    struct Random(u32);

    impl Random {
        fn next(&mut self) -> usize {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 12) as usize
        }
    }

    fn create_indices(width: usize, height: usize, colors: usize, kind: usize) -> Vec<u8> {
        let mut random = Random(1);
        (0..width * height)
            .map(|i| {
                let value = match kind {
                    0 => 0,
                    1 => i % width / 5 + i / width / 3,
                    2 => random.next(),
                    _ => random.next() % 40 / 39 * random.next(),
                };
                (value % colors) as u8
            })
            .collect()
    }

    /// Calls the function with frames of all kinds of sizes and contents.
    fn for_each_frame(mut f: impl FnMut(&GifFrame)) {
        for (width, height) in [(1, 1), (5, 7), (97, 41), (300, 200)] {
            for colors in [1, 2, 3, 4, 5, 16, 100, 256] {
                for kind in 0..4 {
                    f(&GifFrame {
                        left: 3,
                        top: 500,
                        width: width as u16,
                        height: height as u16,
                        delay: kind as u16 * 300,
                        disposal: kind as u8,
                        transparent: (kind == 2).then_some(colors as u8 - 1),
                        palette: (0..colors).map(|i| [i as u8, 7, 255]).collect(),
                        indices: create_indices(width, height, colors, kind),
                    });
                }
            }
        }
    }

    #[test]
    fn test_encode() {
        for_each_frame(|frame| {
            let mut data = Vec::new();
            write_header(&mut data, frame.width, frame.height, Some(5));
            write_frame(&mut data, frame);
            data.push(TRAILER);

            let mut options = gif::DecodeOptions::new();
            options.set_color_output(gif::ColorOutput::Indexed);
            let mut decoder = options.read_info(&data[..]).unwrap();
            let decoded = decoder.read_next_frame().unwrap().unwrap();
            assert!(decoded.buffer[..] == frame.indices);
            assert_eq!((decoded.left, decoded.top), (3, 500));
            assert_eq!(decoded.delay, frame.delay);
            if frame.disposal > 0 {
                assert_eq!(decoded.dispose as u8, frame.disposal);
            }
            assert_eq!(decoded.transparent, frame.transparent);
            assert!(decoder.read_next_frame().unwrap().is_none());
            assert_eq!(decoder.repeat(), gif::Repeat::Finite(5));

            let mut reader = GifReader::new(data).unwrap();
            assert_eq!(reader.repeat, Some(5));
            let decoded = reader.read_frame().unwrap().unwrap();
            assert!(decoded.indices == frame.indices);
            assert!(decoded.palette.starts_with(&frame.palette));
            assert_eq!(decoded.transparent, frame.transparent);
            assert!(reader.read_frame().unwrap().is_none());
        });
    }

    fn encode_with_reference(frame: &GifFrame, interlaced: bool) -> Vec<u8> {
        let mut data = Vec::new();
        let global = [1, 2, 3, 4, 5, 6];
        let mut encoder = gif::Encoder::new(&mut data, frame.width, frame.height, &global).unwrap();
        let buffer = if interlaced {
            let width = frame.width as usize;
            [(0, 8), (4, 8), (2, 4), (1, 2)]
                .into_iter()
                .flat_map(|(start, step)| (start..frame.height as usize).step_by(step))
                .flat_map(|y| frame.indices[y * width..][..width].iter().copied())
                .collect()
        } else {
            frame.indices.clone()
        };
        let frame = gif::Frame {
            width: frame.width,
            height: frame.height,
            interlaced,
            palette: (frame.palette.len() > 2).then(|| frame.palette.concat()),
            buffer: buffer.into(),
            ..gif::Frame::default()
        };
        encoder.write_frame(&frame).unwrap();
        encoder.write_frame(&frame).unwrap();
        drop(encoder);
        data
    }

    #[test]
    fn test_decode() {
        for_each_frame(|frame| {
            for interlaced in [false, true] {
                let mut reader = GifReader::new(encode_with_reference(frame, interlaced)).unwrap();
                assert_eq!(reader.repeat, None);
                for _ in 0..2 {
                    let decoded = reader.read_frame().unwrap().unwrap();
                    assert!(decoded.indices == frame.indices);
                    if frame.palette.len() > 2 {
                        assert!(decoded.palette.starts_with(&frame.palette));
                    } else {
                        assert_eq!(decoded.palette, [[1, 2, 3], [4, 5, 6]]);
                    }
                }
                assert!(reader.read_frame().unwrap().is_none());
            }
        });
    }

    #[test]
    fn test_corrupted_files() {
        let mut random = Random(2);
        for_each_frame(|frame| {
            let data = encode_with_reference(frame, random.next() % 2 == 0);
            for _ in 0..40 {
                let mut corrupted = data.clone();
                for _ in 0..=random.next() % 4 {
                    let index = random.next() % corrupted.len();
                    corrupted[index] = random.next() as u8;
                }
                if random.next() % 4 == 0 {
                    corrupted.truncate(random.next() % corrupted.len());
                }
                if let Ok(mut reader) = GifReader::new(corrupted) {
                    while let Ok(Some(_)) = reader.read_frame() {}
                }
            }
        });
    }
}
