//! The lossy variant of WebP, which consists of a single frame of a VP8 video.

mod arithmetic;
mod cost;
mod decode;
mod encode;
mod filter;
mod predict;
mod quantize;
mod segments;
mod tables;
mod yuv;

pub use decode::{decode, read_size};
pub use encode::encode;

#[cfg(test)]
mod tests {
    use super::{predict::Pixels, *};
    use std::cell::RefCell;

    thread_local! {
        /// The pixels of every macroblock before any filters are applied.
        static RECORDED: RefCell<Vec<Pixels>> = const { RefCell::new(Vec::new()) };
    }

    pub fn record(pixels: &Pixels) {
        RECORDED.with_borrow_mut(|recorded| recorded.push(*pixels));
    }

    fn random(state: &mut u32) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 17;
        *state ^= *state << 5;
        *state >> 8
    }

    /// Encodes and decodes an image, and makes sure that both agree on what is in it.
    fn round_trip(data: &[u8], channels: usize, width: usize, height: usize, q: f32) -> Vec<u8> {
        RECORDED.take();
        let encoded = encode(data, channels, width, height, q);
        let expected = RECORDED.take();
        assert_eq!(read_size(&encoded).unwrap(), (width, height));

        let mut out = Vec::new();
        decode(&encoded, |row| out.extend_from_slice(row)).unwrap();
        assert_eq!(out.len(), width * height * 3);
        let actual = RECORDED.take();
        assert_eq!(actual.len(), expected.len());
        // Everything outside of the macroblock is only there to predict it
        let inside = |pixels: &Pixels| {
            let rows = |start: usize, size: usize| {
                (0..size).flat_map(move |y| {
                    start + y * predict::STRIDE..start + y * predict::STRIDE + size
                })
            };
            rows(predict::LUMA, 16)
                .chain(predict::CHROMA.into_iter().flat_map(|start| rows(start, 8)))
                .map(|i| pixels[i])
                .collect::<Vec<_>>()
        };
        for (i, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(
                inside(actual),
                inside(expected),
                "{i} of {width}x{height}, {q}"
            );
        }
        out
    }

    #[test]
    fn test_encoder_matches_decoder() {
        let mut state = 1;
        for i in 0..300 {
            let [width, height] = [(); 2].map(|()| random(&mut state) as usize % 70 + 1);
            let channels = 3 + i % 2;
            let noise = [1, 8, 64, 256][i / 2 % 4];
            let data: Vec<u8> = (0..width * height * channels)
                .map(|i| {
                    let (x, y) = (i / channels % width, i / channels / width);
                    let value = x * 3 + (y / 9 % 2) * 90 + i % channels * 40;
                    if channels == 4 && i % 4 == 3 {
                        // Some parts that are transparent, and some with a hard edge
                        return if (x / 20 + y / 24) % 2 == 0 {
                            0
                        } else {
                            x as u8 * 4
                        };
                    }
                    (value as u32 + random(&mut state) % noise) as u8
                })
                .collect();
            round_trip(
                &data,
                channels,
                width,
                height,
                (random(&mut state) % 101) as f32,
            );
        }
    }

    #[test]
    fn test_encode_quality() {
        let (width, height) = (100, 75);
        let data: Vec<u8> = (0..width * height)
            .flat_map(|i| [i % width * 2, i / width * 3, 128].map(|value| value as u8))
            .collect();
        for (quality, max_error) in [(0.0, 40), (50.0, 16), (100.0, 6)] {
            let out = round_trip(&data, 3, width, height, quality);
            let error = data.iter().zip(&out).map(|(&a, &b)| a.abs_diff(b)).max();
            assert!(error.unwrap() <= max_error, "{quality}: {error:?}");
        }
    }

    #[test]
    fn test_transparent_pixels() {
        let mut state = 1;
        let mut data: Vec<u8> = (0..64 * 64 * 4).map(|_| random(&mut state) as u8).collect();
        for pixel in data.chunks_exact_mut(4) {
            pixel[3] = 0;
        }
        assert!(encode(&data, 4, 64, 64, 75.0).len() < 100);
        // Pixels that share a color with ones that are nearly transparent have to keep theirs
        let pixels = [[200, 40, 40, 255], [0, 0, 255, 1]];
        let data: Vec<u8> = (0..64 * 64).flat_map(|i| pixels[i % 2]).collect();
        let out = round_trip(&data, 4, 64, 64, 100.0);
        assert!(out.chunks_exact(6).all(|pixel| pixel[0] > pixel[2] + 100));

        let mut data = vec![0; 64 * 64 * 4];
        data.iter_mut()
            .for_each(|value| *value = random(&mut state) as u8);
        data.chunks_exact_mut(4).for_each(|pixel| pixel[3] = 0);
        // A single visible pixel must not make everything around it visible as well
        data[(33 * 64 + 33) * 4 + 3] = 255;
        assert!(encode(&data, 4, 64, 64, 75.0).len() < 200);
    }
}
