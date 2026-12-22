use criterion::{criterion_group, criterion_main, Criterion};
use image::{codecs, DynamicImage, ExtendedColorType, ImageEncoder};
use ril::encodings::webp::{WebPEncoderOptions, WebPStaticEncoder};
use ril::prelude::*;
use std::time::Duration;

const FORMATS: [(ImageFormat, image::ImageFormat, &str); 3] = [
    (ImageFormat::Png, image::ImageFormat::Png, "PNG"),
    (ImageFormat::Jpeg, image::ImageFormat::Jpeg, "JPEG"),
    (ImageFormat::WebP, image::ImageFormat::WebP, "WebP"),
];

/// Encodes an image losslessly, since that is the only kind of WebP image that image-rs can encode.
fn encode_lossless(image: &Image<Rgb>) -> Vec<u8> {
    let options = WebPEncoderOptions::new().with_lossless(true);
    let metadata = EncoderMetadata::from(image).with_config(options);
    let mut out = Vec::new();
    let mut encoder = WebPStaticEncoder::new(&mut out, metadata).unwrap();
    encoder.add_frame(image).unwrap();
    encoder.finish().unwrap();
    out
}

fn encode_image_rs(image: &DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    let (width, height, color) = (image.width(), image.height(), ExtendedColorType::Rgb8);
    let pixels = image.as_bytes();
    match format {
        image::ImageFormat::Png => {
            codecs::png::PngEncoder::new(&mut out).write_image(pixels, width, height, color)
        }
        image::ImageFormat::Jpeg => {
            // This is the default quality of ril
            codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
                .write_image(pixels, width, height, color)
        }
        _ => codecs::webp::WebPEncoder::new_lossless(&mut out)
            .write_image(pixels, width, height, color),
    }
    .unwrap();
    out
}

pub fn bench_codecs(c: &mut Criterion) {
    let image = Image::<Rgb>::open("tests/puffins.jpg").unwrap();
    let other = image::open("tests/puffins.jpg").unwrap();

    let mut c = c.benchmark_group("codecs");
    c.sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));

    for (format, other_format, name) in FORMATS {
        // Both decode the same file
        let mut data = Vec::new();
        image.encode(format, &mut data).unwrap();
        c.bench_function(format!("decode {name} 640x480 (ril)"), |b| {
            b.iter(|| Image::<Rgb>::from_bytes(format, &data).unwrap());
        });
        c.bench_function(format!("decode {name} 640x480 (image-rs)"), |b| {
            b.iter(|| image::load_from_memory_with_format(&data, other_format).unwrap());
        });

        c.bench_function(format!("encode {name} 640x480 (ril)"), |b| {
            b.iter(|| {
                if format == ImageFormat::WebP {
                    return encode_lossless(&image);
                }
                let mut out = Vec::new();
                image.encode(format, &mut out).unwrap();
                out
            });
        });
        c.bench_function(format!("encode {name} 640x480 (image-rs)"), |b| {
            b.iter(|| encode_image_rs(&other, other_format));
        });
    }

    c.bench_function("encode lossy WebP 640x480 (ril)", |b| {
        b.iter(|| {
            let mut out = Vec::new();
            image.encode(ImageFormat::WebP, &mut out).unwrap();
            out
        });
    });
    c.finish();
}

criterion_group!(benches, bench_codecs);
criterion_main!(benches);
