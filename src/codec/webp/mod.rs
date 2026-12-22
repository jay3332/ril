//! Reads and writes WebP images.

mod alpha;
mod container;
mod lossless;
mod lossless_encode;
mod lossy;
mod transform;

use super::{bits::BitReader, DecodeResult};
pub use container::{write_animation, write_image, Container, FrameInfo, ImageParts};
use lossless::{Info, Layout};

/// The pixels of an image, with 4 channels if there is transparency and 3 otherwise.
#[derive(Debug)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    pub data: Vec<u8>,
}

fn decode_lossless(data: &[u8]) -> DecodeResult<Pixels> {
    let mut reader = BitReader::new(data);
    let Info {
        width,
        height,
        has_alpha,
    } = lossless::read_header(&mut reader)?;
    let layout = if has_alpha { Layout::Rgba } else { Layout::Rgb };
    Ok(Pixels {
        width: width as u32,
        height: height as u32,
        has_alpha,
        data: lossless::decode_stream(&mut reader, width, height, layout)?,
    })
}

fn decode_lossy(data: &[u8], alpha: Option<&[u8]>) -> DecodeResult<Pixels> {
    let (width, height) = lossy::read_size(data)?;
    let alpha = alpha
        .map(|data| alpha::decode(data, width, height))
        .transpose()?;
    let channels = if alpha.is_some() { 4 } else { 3 };
    let mut out = Vec::with_capacity(width * height * channels);
    let mut alpha_rows = alpha.iter().flat_map(|alpha| alpha.chunks_exact(width));
    lossy::decode(data, |row| {
        if let Some(alpha) = alpha_rows.next() {
            let pixels = row.chunks_exact(3).zip(alpha);
            out.extend(pixels.flat_map(|(color, &alpha)| [color[0], color[1], color[2], alpha]));
        } else {
            out.extend_from_slice(row);
        }
    })?;
    Ok(Pixels {
        width: width as u32,
        height: height as u32,
        has_alpha: alpha.is_some(),
        data: out,
    })
}

/// Decodes the image that consists of the given parts of a file.
pub fn decode_image(data: &[u8], parts: &ImageParts) -> DecodeResult<Pixels> {
    if parts.is_lossless {
        return decode_lossless(&data[parts.image.clone()]);
    }
    let alpha = parts.alpha.clone().map(|range| &data[range]);
    decode_lossy(&data[parts.image.clone()], alpha)
}

/// The largest width and height an image can have.
pub const MAX_SIZE: u32 = 16383;

/// An image that was not made a part of a file yet.
pub struct EncodedImage {
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
    is_lossless: bool,
    image: Vec<u8>,
    alpha: Option<Vec<u8>>,
}

/// Encodes an image with 3 or 4 channels, which can be no larger than [`MAX_SIZE`].
///
/// The quality is between 0 and 100. It is how much effort to put into compressing lossless images.
pub fn encode_image(
    data: &[u8],
    channels: usize,
    width: u32,
    height: u32,
    quality: f32,
    is_lossless: bool,
) -> EncodedImage {
    debug_assert_eq!(data.len(), width as usize * height as usize * channels);
    let has_alpha = channels == 4 && data.chunks_exact(4).any(|pixel| pixel[3] != 255);
    let (columns, rows) = (width as usize, height as usize);
    let (image, alpha) = if is_lossless {
        let image = lossless_encode::encode(data, channels, columns, rows, quality);
        (image, None)
    } else {
        let alpha = has_alpha.then(|| {
            let values = data.chunks_exact(4).map(|pixel| pixel[3]);
            alpha::encode(values, columns, rows)
        });
        let image = lossy::encode(data, channels, columns, rows, quality);
        (image, alpha)
    };
    EncodedImage {
        width,
        height,
        has_alpha,
        is_lossless,
        image,
        alpha,
    }
}
