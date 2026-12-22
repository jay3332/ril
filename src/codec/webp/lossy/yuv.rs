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

/// Converts 8 pixels to their luminance.
#[inline(always)]
fn to_luma([r, g, b]: [Bytes8; 3]) -> Bytes8 {
    // This keeps 7 bits after the point
    let scale = |value: Bytes8, factor: u16| {
        let value = Ints::from_bytes(value).shift_left::<7>();
        value.mul_high_unsigned(Ints::splat(factor as i16))
    };
    // All of these are rounded down, which has to be made up for as well
    let sum = scale(r, 16_839)
        .add(scale(g, 33_059))
        .add(scale(b, 6420))
        .add(Ints::splat((16 << 7) + 64 + 1));
    sum.shift_right::<7>().to_bytes()
}

/// Converts pixels to their luminance, where all rows have to have the same length.
pub fn to_luma_row(rgb: [&[u8]; 3], out: &mut [u8]) {
    let mut x = 0;
    for chunk in out.chunks_exact_mut(8) {
        let pixels = rgb.map(|row| Bytes8::new(*row[x..].first_chunk().unwrap()));
        chunk.copy_from_slice(&to_luma(pixels).to_array());
        x += 8;
    }
}

/// Averages colors in a way that is closer to how bright they appear to be, as the luminance already is exact.
pub struct ColorAverages {
    /// The brightness of each value.
    brightness: [u16; 256],
    /// The sum of 4 values for a sum of 4 brightnesses, which is divided by 16.
    values: Box<[i16; 4096]>,
}

impl ColorAverages {
    pub fn new() -> Self {
        // This is what other encoders use, and results in the smallest error after converting back to RGB
        const GAMMA: f32 = 0.8;
        let brightness = std::array::from_fn(|value| {
            ((value as f32 / 255.0).powf(GAMMA) * 16_380.0).round() as u16
        });
        let values = std::array::from_fn(|sum| {
            let value = (sum as f32 / 4095.0).powf(1.0 / GAMMA);
            (value * 1020.0).round() as i16
        });
        Self {
            brightness,
            values: Box::new(values),
        }
    }

    /// Returns 4 times the average of some values.
    #[inline(always)]
    fn get(&self, values: [u8; 4]) -> i16 {
        let [a, b, c, d] = values.map(|value| self.brightness[value as usize] as usize);
        self.values[(a + b + c + d + 8) >> 4 & 4095]
    }
}

/// Converts two rows of pixels to a single row of colors with half as many values.
pub fn to_chroma_row(
    averages: &ColorAverages,
    rgb: [[&[u8]; 2]; 3],
    out_u: &mut [u8],
    out_v: &mut [u8],
) {
    let mut x = 0;
    for (out_u, out_v) in out_u.chunks_exact_mut(8).zip(out_v.chunks_exact_mut(8)) {
        // These are sums of 2x2 pixels
        let [r, g, b] = rgb.map(|rows| {
            let rows: [&[u8; 16]; 2] = rows.map(|row| row[x..].first_chunk().unwrap());
            Ints::new(&std::array::from_fn(|i| {
                let [a, b] = rows.map(|row| [row[i * 2], row[i * 2 + 1]]);
                averages.get([a[0], a[1], b[0], b[1]])
            }))
        });
        let zero = Ints::splat(0);
        let center = Ints::splat(128);
        let u = r.combine(-9719, g, -19_081).add(b.combine(28_800, zero, 0));
        let v = r.combine(28_800, g, -24_116).add(b.combine(-4684, zero, 0));
        out_u.copy_from_slice(&u.narrow::<18>().add(center).to_bytes().to_array());
        out_v.copy_from_slice(&v.narrow::<18>().add(center).to_bytes().to_array());
        x += 16;
    }
}
