//! Scales up channels that are stored in a lower resolution, and converts them to RGB.

use crate::codec::simd::{interleave, Bytes8, Ints};

/// Doubles the width, where each value is a mix of the closest one and the one next to it.
pub fn double_width(source: &[u8], out: &mut [u8]) {
    let last = source.len() - 1;
    let get = |i: usize| source[i.min(last)] as u16;
    let mut mix = |i: usize| {
        let value = get(i) * 3 + 2;
        // The rounding is not the same for both, as everything would become slightly brighter otherwise
        out[i * 2] = ((value - 1 + get(i.saturating_sub(1))) >> 2) as u8;
        out[i * 2 + 1] = ((value + get(i + 1)) >> 2) as u8;
    };
    mix(0);
    mix(last);

    if last > 1 {
        let len = last - 1;
        let (before, middle, after) = (&source[..len], &source[1..=len], &source[2..]);
        let out = out[2..].chunks_exact_mut(2);
        for (((&before, &middle), &after), out) in before.iter().zip(middle).zip(after).zip(out) {
            let value = middle as u16 * 3 + 2;
            out[0] = ((value - 1 + before as u16) >> 2) as u8;
            out[1] = ((value + after as u16) >> 2) as u8;
        }
    }
}

/// Mixes a row with the one that is the second closest.
pub fn mix_rows(near: &[u8], far: &[u8], out: &mut [u8]) {
    for ((&near, &far), out) in near.iter().zip(far).zip(out) {
        *out = ((near as u16 * 3 + far as u16 + 2) >> 2) as u8;
    }
}

/// Mixes a row with the one that is the second closest, and doubles the width of it. `sums` is temporary, and
/// needs space for two more values than there are.
pub fn mix_and_double(near: &[u8], far: &[u8], sums: &mut [u16], out: &mut [u8]) {
    let len = near.len();
    let sums = &mut sums[..len + 2];
    for ((&near, &far), sum) in near.iter().zip(far).zip(&mut sums[1..]) {
        *sum = near as u16 * 3 + far as u16;
    }
    // There is nothing on either side of the row
    sums[0] = sums[1];
    sums[len + 1] = sums[len];

    let (before, middle, after) = (&sums[..len], &sums[1..=len], &sums[2..]);
    let out = out.chunks_exact_mut(2);
    for (((&before, &middle), &after), out) in before.iter().zip(middle).zip(after).zip(out) {
        let value = middle * 3;
        out[0] = ((value + before + 8) >> 4) as u8;
        out[1] = ((value + after + 7) >> 4) as u8;
    }
}

/// Converts 8 pixels from YCbCr to RGB.
#[inline(always)]
fn to_rgb([y, cb, cr]: [Bytes8; 3]) -> [Bytes8; 3] {
    /// The result is multiplied by this, which is needed to round it.
    const BITS: i32 = 6;
    /// Turns a factor into what it should be multiplied by after shifting the value to the left by 8 bits.
    const fn factor(value: f64) -> i16 {
        (value * (1 << (BITS + 7)) as f64 + 0.5) as i16
    }

    let middle = Ints::splat(128);
    let y = Ints::from_bytes(y)
        .shift_left::<BITS>()
        .add(Ints::splat(1 << (BITS - 1)));
    let cb = Ints::from_bytes(cb).sub(middle).shift_left::<8>();
    let cr = Ints::from_bytes(cr).sub(middle).shift_left::<8>();

    let r = y.add(cr.mul_high(const { factor(1.402) }));
    let g = y
        .sub(cb.mul_high(const { factor(0.344_136) }))
        .sub(cr.mul_high(const { factor(0.714_136) }));
    let b = y.add(cb.mul_high(const { factor(1.772) }));
    [r, g, b].map(|value| value.shift_right::<BITS>().to_bytes())
}

/// Combines three channels, where `IS_YCC` is whether they have to be converted from YCbCr.
pub fn combine_channels<const IS_YCC: bool>(channels: [&[u8]; 3], out: &mut [u8]) {
    let width = out.len() / 3;
    let [a, b, c] = channels.map(|channel| &channel[..width]);
    let convert = |channels: [Bytes8; 3]| if IS_YCC { to_rgb(channels) } else { channels };

    let chunks = a
        .chunks_exact(8)
        .zip(b.chunks_exact(8))
        .zip(c.chunks_exact(8));
    for (((a, b), c), out) in chunks.zip(out.chunks_exact_mut(24)) {
        let channels = [a, b, c].map(|channel| Bytes8::new(channel.try_into().unwrap()));
        interleave(convert(channels), out.try_into().unwrap());
    }

    let start = width / 8 * 8;
    if start < width {
        let channels = [a, b, c].map(|channel| {
            let mut padded = [0; 8];
            padded[..width - start].copy_from_slice(&channel[start..]);
            Bytes8::new(padded)
        });
        let mut pixels = [0; 24];
        interleave(convert(channels), &mut pixels);
        out[start * 3..].copy_from_slice(&pixels[..(width - start) * 3]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ycc() {
        let mut different = 0;
        for i in 0..1_u32 << 15 {
            let [y, cb, cr] = [i * 37 % 256, i * 91 / 7 % 256, i / 128].map(|value| value as u8);
            let mut out = [0; 27];
            combine_channels::<true>([&[y; 9], &[cb; 9], &[cr; 9]], &mut out);
            assert_eq!(out[..3], out[24..]);

            let (y, cb, cr) = (y as f64, cb as f64 - 128.0, cr as f64 - 128.0);
            let expected = [
                y + 1.402 * cr,
                y - 0.344_136 * cb - 0.714_136 * cr,
                y + 1.772 * cb,
            ];
            for (value, expected) in out.into_iter().zip(expected) {
                let expected = expected.round().clamp(0.0, 255.0);
                assert!((value as f64 - expected).abs() <= 1.0);
                different += u32::from(value as f64 != expected);
            }
        }
        // Not every value is rounded correctly, but almost all are
        assert!(different < 3 * (1 << 15) / 25, "{different}");
    }

    #[test]
    fn test_upsampling() {
        for len in 1..40 {
            let near = (0..len).map(|i| (i * 91 % 256) as u8).collect::<Vec<_>>();
            let mut out = vec![0; len * 2];
            double_width(&near, &mut out);
            let mut both = vec![0; len * 2];
            mix_and_double(&near, &near, &mut vec![0; len + 2], &mut both);
            for i in 0..len * 2 {
                let other = if i % 2 == 0 {
                    (i / 2).saturating_sub(1)
                } else {
                    (i / 2 + 1).min(len - 1)
                };
                let expected = near[i / 2] as f64 * 0.75 + near[other] as f64 * 0.25;
                assert!((out[i] as f64 - expected).abs() < 1.0);
                assert!((both[i] as f64 - expected).abs() < 1.0);
            }
        }
    }
}
