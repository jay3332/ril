use criterion::{
    criterion_group, criterion_main, measurement::WallTime, BenchmarkGroup, Criterion,
};
use image::{codecs, DynamicImage, ExtendedColorType, ImageEncoder};
use ril::encodings::webp::{WebPEncoderOptions, WebPStaticEncoder};
use ril::prelude::*;
use std::time::Duration;

const FORMATS: [(ImageFormat, image::ImageFormat, &str); 4] = [
    (ImageFormat::Png, image::ImageFormat::Png, "PNG"),
    (ImageFormat::Jpeg, image::ImageFormat::Jpeg, "JPEG"),
    (ImageFormat::Gif, image::ImageFormat::Gif, "GIF"),
    (ImageFormat::WebP, image::ImageFormat::WebP, "lossless WebP"),
];

fn encode(image: &Image<Rgb>, format: ImageFormat) -> Vec<u8> {
    let mut out = Vec::new();
    if format != ImageFormat::WebP {
        image.encode(format, &mut out).unwrap();
        return out;
    }

    // image-rs can only encode lossless WebP images, and only as fast as possible
    let options = WebPEncoderOptions::new()
        .with_lossless(true)
        .with_quality(0.0);
    let metadata = EncoderMetadata::from(image).with_config(options);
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
        image::ImageFormat::Gif => {
            codecs::gif::GifEncoder::new(&mut out).encode(pixels, width, height, color)
        }
        _ => codecs::webp::WebPEncoder::new_lossless(&mut out)
            .write_image(pixels, width, height, color),
    }
    .unwrap();
    out
}

/// Decodes the same file with both.
fn bench_decode(
    c: &mut BenchmarkGroup<'_, WallTime>,
    format: ImageFormat,
    other_format: image::ImageFormat,
    name: &str,
    data: &[u8],
) {
    c.bench_function(format!("decode {name} 640x480 (ril)"), |b| {
        b.iter(|| Image::<Rgb>::from_bytes(format, data).unwrap());
    });
    c.bench_function(format!("decode {name} 640x480 (image-rs)"), |b| {
        b.iter(|| image::load_from_memory_with_format(data, other_format).unwrap());
    });
}

pub fn bench_codecs(c: &mut Criterion) {
    let image = Image::<Rgb>::open("tests/puffins.jpg").unwrap();
    let other = image::open("tests/puffins.jpg").unwrap();

    let mut c = c.benchmark_group("codecs");
    c.sample_size(20)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2));

    for (format, other_format, name) in FORMATS {
        bench_decode(&mut c, format, other_format, name, &encode(&image, format));
        c.bench_function(format!("encode {name} 640x480 (ril)"), |b| {
            b.iter(|| encode(&image, format));
        });
        c.bench_function(format!("encode {name} 640x480 (image-rs)"), |b| {
            b.iter(|| encode_image_rs(&other, other_format));
        });
    }

    // image-rs cannot encode these
    let mut data = Vec::new();
    image.encode(ImageFormat::WebP, &mut data).unwrap();
    bench_decode(
        &mut c,
        ImageFormat::WebP,
        image::ImageFormat::WebP,
        "lossy WebP",
        &data,
    );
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
