//! Converts between colors and how they are stored in lossy images.

use crate::codec::simd::{interleave, Bytes8, Ints};

/// Doubles the width of a row of colors, which is in between two others.
///
/// The colors of every pixel are a weighted average of the 4 closest ones that are stored.
pub fn upsample(near: &[u8], far: &[u8], sums: &mut [u16], out: &mut [u8]) {
    let len = near.len();
    // There is another value on both sides, so that the first and last ones do not have to be special
    let sums = &mut sums[..len + 2];
    for ((sum, &near), &far) in sums[1..=len].iter_mut().zip(near).zip(far) {
        *sum = 3 * near as u16 + far as u16;
    }
    sums[0] = sums[1];
    sums[len + 1] = sums[len];
    let pairs = sums.iter().zip(&sums[1..]);
    // The first pixel is on the right side of the first pair
    for (out, (&left, &right)) in out.chunks_exact_mut(2).zip(pairs) {
        out[0] = ((3 * left + right + 8) >> 4) as u8;
        out[1] = ((left + 3 * right + 8) >> 4) as u8;
    }
}

/// Converts 8 pixels to RGB.
#[inline(always)]
fn to_rgb(y: Bytes8, u: Bytes8, v: Bytes8) -> [Bytes8; 3] {
    // Shifting this first results in the same as `y * factor >> 8`
    let scale = |value: Bytes8, factor: u16| {
        let value = Ints::from_bytes(value).shift_left::<8>();
        value.mul_high_unsigned(Ints::splat(factor as i16))
    };
    let y = scale(y, 19_077);
    let r = y.add(scale(v, 26_149)).sub(Ints::splat(14_234));
    let g = y
        .add(Ints::splat(8708))
        .sub(scale(u, 6419))
        .sub(scale(v, 13_320));
    // The largest values of this do not fit, but they would be limited to 255 later anyway
    let b = scale(u, 33_050).sub(Ints::splat(17_685)).saturating_add(y);
    [r, g, b].map(|value| value.shift_right::<6>().to_bytes())
}

/// Converts a row of pixels, for which the other rows need to have space for up to 7 more of them.
pub fn convert_row(y: &[u8], u: &[u8], v: &[u8], out: &mut [u8]) {
    let load = |row: &[u8], x: usize| Bytes8::new(*row[x..].first_chunk().unwrap());
    let mut chunks = out.chunks_exact_mut(24);
    let mut x = 0;
    for chunk in &mut chunks {
        let rgb = to_rgb(load(y, x), load(u, x), load(v, x));
        interleave(rgb, chunk.try_into().unwrap());
        x += 8;
    }
    let rest = chunks.into_remainder();
    if !rest.is_empty() {
        let mut chunk = [0; 24];
        interleave(to_rgb(load(y, x), load(u, x), load(v, x)), &mut chunk);
        rest.copy_from_slice(&chunk[..rest.len()]);
    }
}
