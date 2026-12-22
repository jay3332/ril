//! Reads the chunks that images and animations are made up of.

use super::DecodeResult;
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub x: u32,
    pub y: u32,
    /// How long the frame is shown for in milliseconds.
    pub duration: u32,
    /// Whether to clear the area of this frame before the next one.
    pub is_disposed: bool,
    pub parts: ImageParts,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// How many times to play the animation, where 0 means forever.
    pub loop_count: u16,
    pub frames: Vec<FrameInfo>,
}

fn read_u24(data: &[u8]) -> u32 {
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
                frames: vec![FrameInfo {
                    x: 0,
                    y: 0,
                    duration: 0,
                    is_disposed: false,
                    parts: find_image(data, start..end)?,
                }],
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
                    container.frames.push(FrameInfo {
                        x: read_u24(header) * 2,
                        y: read_u24(&header[3..]) * 2,
                        duration: read_u24(&header[12..]),
                        is_disposed: header[15] & 1 != 0,
                        parts: find_image(data, chunk.start + header.len()..chunk.end)?,
                    });
                }
                _ => (),
            }
        }
        Ok(container)
    }
}
