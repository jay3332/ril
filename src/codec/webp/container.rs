//! Reads the chunks that images and animations are made up of.

use super::{DecodeResult, EncodedImage};
use std::ops::Range;

const TOO_SHORT: &str = "unexpected end of file";

/// The parts of a file that a single image consists of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageParts {
    pub image: Range<usize>,
    pub is_lossless: bool,
    /// The transparency of a lossy image, which is stored on its own.
    pub alpha: Option<Range<usize>>,
}

/// How a frame of an animation is shown.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct FrameInfo {
    pub x: u32,
    pub y: u32,
    /// How long the frame is shown for in milliseconds.
    pub duration: u32,
    /// Whether to clear the area of this frame before the next one.
    pub is_disposed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// How many times to play the animation, where 0 means forever.
    pub loop_count: u16,
    pub frames: Vec<(FrameInfo, ImageParts)>,
}

const fn read_u24(data: &[u8]) -> u32 {
    u32::from_le_bytes([data[0], data[1], data[2], 0])
}

/// Finds the next chunk in the range, and removes it from there.
fn next_chunk(data: &[u8], range: &mut Range<usize>) -> Option<([u8; 4], Range<usize>)> {
    let header = data.get(range.clone())?.first_chunk::<8>()?;
    let [a, b, c, d, len @ ..] = *header;
    let len = u32::from_le_bytes(len) as usize;
    let start = range.start + 8;
    // Allow the last chunk to be cut off, as it might still be possible to decode what is there. Chunks always
    // take up an even amount of bytes.
    let end = start.saturating_add(len).min(range.end);
    range.start = end.saturating_add(len % 2).min(range.end);
    Some(([a, b, c, d], start..end))
}

/// Finds everything that belongs to an image.
fn find_image(data: &[u8], mut range: Range<usize>) -> DecodeResult<ImageParts> {
    let mut alpha = None;
    while let Some((kind, chunk)) = next_chunk(data, &mut range) {
        match &kind {
            b"ALPH" => alpha = Some(chunk),
            b"VP8 " | b"VP8L" => {
                let is_lossless = kind == *b"VP8L";
                return Ok(ImageParts {
                    image: chunk,
                    is_lossless,
                    alpha: alpha.filter(|_| !is_lossless),
                });
            }
            _ => (),
        }
    }
    Err("missing image data")
}

impl Container {
    pub fn new(data: &[u8]) -> DecodeResult<Self> {
        let header = data.first_chunk::<12>().ok_or(TOO_SHORT)?;
        if !header.starts_with(b"RIFF") || !header.ends_with(b"WEBP") {
            return Err("missing WebP signature");
        }

        let start = header.len();
        let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
        let end = data.len().min(len.saturating_add(8)).max(start);
        let mut range = start..end;
        let (kind, chunk) = next_chunk(data, &mut range).ok_or(TOO_SHORT)?;
        let is_animated =
            kind == *b"VP8X" && data[chunk].first().is_some_and(|flags| flags & 2 != 0);
        if !is_animated {
            return Ok(Self {
                loop_count: 1,
                frames: vec![(FrameInfo::default(), find_image(data, start..end)?)],
            });
        }

        let mut container = Self {
            loop_count: 0,
            frames: Vec::new(),
        };
        while let Some((kind, chunk)) = next_chunk(data, &mut range) {
            let content = &data[chunk.clone()];
            match &kind {
                b"ANIM" => {
                    let [_, _, _, _, a, b] = *content.first_chunk().ok_or(TOO_SHORT)?;
                    container.loop_count = u16::from_le_bytes([a, b]);
                }
                b"ANMF" => {
                    let header = content.first_chunk::<16>().ok_or(TOO_SHORT)?;
                    let info = FrameInfo {
                        x: read_u24(header) * 2,
                        y: read_u24(&header[3..]) * 2,
                        duration: read_u24(&header[12..]),
                        is_disposed: header[15] & 1 != 0,
                    };
                    let parts = find_image(data, chunk.start + header.len()..chunk.end)?;
                    container.frames.push((info, parts));
                }
                _ => (),
            }
        }
        Ok(container)
    }
}

const HAS_ALPHA: u8 = 1 << 4;
const IS_ANIMATED: u8 = 1 << 1;

fn write_u24(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes()[..3]);
}

/// Adds a chunk with whatever the function writes.
fn write_chunk(out: &mut Vec<u8>, kind: [u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    out.extend_from_slice(&kind);
    out.extend_from_slice(&[0; 4]);
    let start = out.len();
    f(out);
    let len = out.len() - start;
    out[start - 4..start].copy_from_slice(&(len as u32).to_le_bytes());
    if len % 2 == 1 {
        out.push(0);
    }
}

fn write_file(f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = Vec::new();
    write_chunk(&mut out, *b"RIFF", |out| {
        out.extend_from_slice(b"WEBP");
        f(out);
    });
    out
}

/// Writes the header that is needed for everything other than a single bitstream.
fn write_features(out: &mut Vec<u8>, flags: u8, width: u32, height: u32) {
    write_chunk(out, *b"VP8X", |out| {
        out.extend_from_slice(&[flags, 0, 0, 0]);
        write_u24(out, width - 1);
        write_u24(out, height - 1);
    });
}

impl EncodedImage {
    fn write(&self, out: &mut Vec<u8>) {
        if let Some(alpha) = &self.alpha {
            write_chunk(out, *b"ALPH", |out| out.extend_from_slice(alpha));
        }
        let kind = if self.is_lossless { b"VP8L" } else { b"VP8 " };
        write_chunk(out, *kind, |out| out.extend_from_slice(&self.image));
    }
}

/// Creates a file with a single image.
pub fn write_image(image: &EncodedImage) -> Vec<u8> {
    write_file(|out| {
        if image.alpha.is_some() {
            write_features(out, HAS_ALPHA, image.width, image.height);
        }
        image.write(out);
    })
}

/// Creates a file with multiple images.
pub fn write_animation<'a>(
    (width, height): (u32, u32),
    loop_count: u16,
    frames: impl Iterator<Item = &'a (FrameInfo, EncodedImage)> + Clone,
) -> Vec<u8> {
    write_file(|out| {
        let has_alpha = frames.clone().any(|(_, image)| image.has_alpha);
        let flags = IS_ANIMATED | if has_alpha { HAS_ALPHA } else { 0 };
        write_features(out, flags, width, height);
        write_chunk(out, *b"ANIM", |out| {
            // The first 4 bytes are the background color, which is ignored by almost everything
            out.extend_from_slice(&[0; 4]);
            out.extend_from_slice(&loop_count.to_le_bytes());
        });
        for (info, image) in frames {
            write_chunk(out, *b"ANMF", |out| {
                for value in [
                    info.x / 2,
                    info.y / 2,
                    image.width - 1,
                    image.height - 1,
                    info.duration.min(0xFF_FFFF),
                ] {
                    write_u24(out, value);
                }
                out.push(info.is_disposed as u8);
                image.write(out);
            });
        }
    })
}
