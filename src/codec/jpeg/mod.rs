//! Reads and writes the JPEG format.

mod dct;
mod decode;
mod encode;
mod huffman;
mod upsample;

pub use decode::{decode_jpeg, Color};
pub use encode::{encode_jpeg, Layout};

/// The index of each coefficient when they are ordered by their frequency.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[cfg(test)]
mod tests {
    use super::*;
    use jpeg_encoder::{ColorType, SamplingFactor};

    struct Random(u32);

    impl Random {
        fn next(&mut self) -> usize {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 12) as usize
        }
    }

    /// Returns something that has smooth parts, edges and noise.
    fn create_pixels(width: usize, height: usize, channels: usize) -> Vec<u8> {
        let mut random = Random(1);
        (0..width * height * channels)
            .map(|i| {
                let (x, y) = (i / channels % width, i / channels / width);
                let value = match (x / 24 + y / 24) % 3 {
                    0 => (x * 3 + y * 2) * (i % channels + 1),
                    1 => 200 * (i % channels % 2),
                    _ => 100 + random.next() % 60,
                };
                value.min(255) as u8
            })
            .collect()
    }

    /// Calls the function with all kinds of files.
    fn for_each_file(mut f: impl FnMut(&str, &[u8])) {
        let mut encode = |(width, height), color, sampling, is_progressive, restart| {
            let channels = match color {
                ColorType::Luma => 1,
                ColorType::Rgb => 3,
                _ => 4,
            };
            let mut out = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut out, 85);
            encoder.set_sampling_factor(sampling);
            encoder.set_progressive(is_progressive);
            encoder.set_optimized_huffman_tables(restart == 0);
            if restart > 0 {
                encoder.set_restart_interval(restart);
            }
            let pixels = create_pixels(width, height, channels);
            encoder
                .encode(&pixels, width as u16, height as u16, color)
                .unwrap();
            let name =
                format!("{width}x{height} {color:?} {sampling:?} {is_progressive} {restart}");
            f(&name, &out);
        };

        for size in [(1, 1), (7, 19), (33, 8), (90, 61)] {
            for is_progressive in [false, true] {
                for restart in [0, 3] {
                    for sampling in [
                        SamplingFactor::F_1_1,
                        SamplingFactor::F_2_1,
                        SamplingFactor::F_1_2,
                        SamplingFactor::F_2_2,
                        SamplingFactor::F_4_1,
                        SamplingFactor::F_1_4,
                    ] {
                        encode(size, ColorType::Rgb, sampling, is_progressive, restart);
                    }
                    for color in [ColorType::Luma, ColorType::Cmyk, ColorType::CmykAsYcck] {
                        let sampling = SamplingFactor::F_1_1;
                        encode(size, color, sampling, is_progressive, restart);
                    }
                }
            }
        }
    }

    #[test]
    fn test_all_formats() {
        for_each_file(|name, data| {
            let image = decode_jpeg(data).unwrap();
            let mut decoder = jpeg_decoder::Decoder::new(data);
            let mut expected = decoder.decode().unwrap();
            if decoder.info().unwrap().pixel_format == jpeg_decoder::PixelFormat::CMYK32 {
                let pixels = expected.chunks_exact(4).flat_map(|pixel| {
                    let k = 255.0 - pixel[3] as f32;
                    [0, 1, 2].map(|i| ((255.0 - pixel[i] as f32) * k / 255.0).round() as u8)
                });
                expected = pixels.collect();
            }

            assert_eq!(image.data.len(), expected.len(), "{name}");
            let differences = image
                .data
                .iter()
                .zip(&expected)
                .map(|(a, b)| a.abs_diff(*b));
            assert!(differences.max().unwrap() <= 4, "{name}");
        });
    }

    #[test]
    fn test_corrupted_files() {
        let mut random = Random(2);
        for_each_file(|_, data| {
            for _ in 0..30 {
                let mut corrupted = data.to_vec();
                for _ in 0..=random.next() % 4 {
                    let index = random.next() % corrupted.len();
                    corrupted[index] = random.next() as u8;
                }
                if random.next() % 4 == 0 {
                    corrupted.truncate(random.next() % corrupted.len());
                }
                let _ = decode_jpeg(&corrupted);
            }
        });
    }

    #[test]
    fn test_encode() {
        for (width, height) in [(1, 1), (7, 19), (33, 8), (90, 61)] {
            for (layout, channels) in [(Layout::Luma, 1), (Layout::Rgb, 3), (Layout::Rgba, 4)] {
                for quality in [0, 30, 89, 90, 100] {
                    let pixels = create_pixels(width, height, channels);
                    let size = (width as u16, height as u16);
                    let out = encode_jpeg(size, layout, &pixels, quality, Vec::new());
                    let image = decode_jpeg(&out).unwrap();
                    assert_eq!((image.width, image.height), (width as u32, height as u32));
                    let expected = jpeg_decoder::Decoder::new(&out[..]).decode().unwrap();
                    let differences = image.data.iter().zip(&expected);
                    assert!(differences.map(|(a, b)| a.abs_diff(*b)).max().unwrap() <= 4);

                    if quality == 100 {
                        let differences = pixels
                            .chunks_exact(channels)
                            .flat_map(|pixel| &pixel[..channels.min(3)])
                            .zip(&image.data)
                            .map(|(a, b)| a.abs_diff(*b));
                        assert!(differences.max().unwrap() <= 5);
                    }
                }
            }
        }
    }
}
