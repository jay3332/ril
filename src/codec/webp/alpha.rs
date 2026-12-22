//! Reads and writes the transparency of lossy images, which is stored as an image of its own.

use super::{lossless, lossless_encode};
use crate::codec::{bits::BitReader, DecodeResult};

/// Returns the alpha value of every pixel.
pub fn decode(data: &[u8], width: usize, height: usize) -> DecodeResult<Vec<u8>> {
    let (&flags, data) = data.split_first().ok_or(lossless::END)?;
    let mut out = match flags & 3 {
        0 => data.get(..width * height).ok_or(lossless::END)?.to_vec(),
        1 => {
            let mut reader = BitReader::new(data);
            lossless::decode_stream(&mut reader, width, height, lossless::Layout::Green)?
        }
        _ => return Err("unknown compression of the alpha channel"),
    };

    let filter = flags >> 2 & 3;
    if filter > 0 {
        let (first, _) = out.split_at_mut(width);
        add_left(first);
        for y in 1..height {
            let (above, row) = out[(y - 1) * width..(y + 1) * width].split_at_mut(width);
            match filter {
                1 => {
                    row[0] = row[0].wrapping_add(above[0]);
                    add_left(row);
                }
                2 => {
                    for (value, above) in row.iter_mut().zip(above) {
                        *value = value.wrapping_add(*above);
                    }
                }
                _ => {
                    let mut left = above[0];
                    let mut upper_left = above[0];
                    for (value, &mut above) in row.iter_mut().zip(above) {
                        let prediction = left as i16 + above as i16 - upper_left as i16;
                        left = value.wrapping_add(prediction.clamp(0, 255) as u8);
                        *value = left;
                        upper_left = above;
                    }
                }
            }
        }
    }
    Ok(out)
}

fn add_left(row: &mut [u8]) {
    let mut left = 0_u8;
    for value in row {
        left = left.wrapping_add(*value);
        *value = left;
    }
}

/// Encodes the alpha value of every pixel without losing any precision.
pub fn encode(alpha: impl Iterator<Item = u8>, width: usize, height: usize) -> Vec<u8> {
    let pixels = alpha.map(|value| [0, value, 0, 255]).collect::<Vec<_>>();
    // Images already have better filters than the ones that exist only for this, so these are not used
    let mut out = vec![1];
    out.extend(lossless_encode::encode_stream(&pixels, width, height, 30.0));
    out
}
