use criterion::{criterion_group, criterion_main, Criterion};
use ril::encodings::gif::{GifDecoder, GifEncoder};
use ril::prelude::*;
use std::io::Cursor;
use std::ops::Not;
use std::time::Duration;

const RAW: &[u8] = include_bytes!("../benches/invert_sample.gif");

pub fn bench_invert_gif(c: &mut Criterion) {
    let mut c = c.benchmark_group("invert_gif");
    c.sample_size(10)
        .warm_up_time(Duration::from_millis(1500))
        .measurement_time(Duration::from_secs(10));

    c.bench_function("invert_gif ril (combinator)", |b| {
        let mut out = Vec::new();
        b.iter(|| {
            out = Vec::new();
            let seq = GifDecoder::new()
                .decode_sequence(RAW)
                .unwrap()
                .map(|frame| frame.unwrap().map_image(Image::not))
                .collect::<ImageSequence<Rgb>>();

            GifEncoder::encode_sequence(&seq, &mut out).unwrap();
        });
        std::fs::write("benches/out/invert_ril_combinator.gif", &out).unwrap();
    });

    c.bench_function("invert_gif ril (lazy encode)", |b| {
        let mut out = Vec::new();
        b.iter(|| {
            let mut seq = GifDecoder::<Rgb, _>::new()
                .decode_sequence(RAW)
                .unwrap()
                .peekable();

            out = Vec::new();
            let mut encoder =
                GifEncoder::new(&mut out, seq.peek().unwrap().as_ref().unwrap()).unwrap();

            for frame in seq {
                let frame = frame.unwrap().map_image(Image::not);
                encoder.add_frame(&frame).unwrap();
            }
            encoder.finish().unwrap();
        });
        std::fs::write("benches/out/invert_ril_lazy.gif", &out).unwrap();
    });

    c.bench_function("invert_gif ril (for loop)", |b| {
        let mut out = Vec::new();
        b.iter(|| {
            let mut seq = ImageSequence::<Rgb>::new();
            out = Vec::new();

            for frame in GifDecoder::new().decode_sequence(RAW).unwrap() {
                seq.push_frame(frame.unwrap().map_image(Image::not));
            }

            GifEncoder::encode_sequence(&seq, &mut out).unwrap();
        });
        std::fs::write("benches/out/invert_ril_for.gif", &out).unwrap();
    });

    // Decoding as `Paletted8` keeps each frame as a byte of index per pixel, so inverting rewrites
    // only the palettes and the index buffers are passed through to the encoder untouched.
    c.bench_function("invert_gif ril (paletted)", |b| {
        let mut out = Vec::new();
        b.iter(|| {
            out = Vec::new();
            let seq = GifDecoder::new()
                .decode_sequence(RAW)
                .unwrap()
                .map(|frame| frame.unwrap().map_image(Image::not))
                .collect::<ImageSequence<Paletted8<Rgb>>>();

            GifEncoder::encode_sequence(&seq, &mut out).unwrap();
        });
        std::fs::write("benches/out/invert_ril_paletted.gif", &out).unwrap();
    });

    c.bench_function("invert_gif image-rs (low-level)", |b| {
        let mut out = Vec::new();
        b.iter(|| {
            use image::codecs::gif::{GifDecoder, GifEncoder};
            use image::AnimationDecoder;

            out = Vec::new();
            let decoder = GifDecoder::new(Cursor::new(RAW)).unwrap();
            // This is the default speed of ril
            let mut encoder = GifEncoder::new_with_speed(&mut out, 10);

            decoder.into_frames().for_each(|frame| {
                let mut frame = frame.unwrap();
                let buffer = frame.buffer_mut();
                image::imageops::invert(buffer);

                encoder.encode_frame(frame).unwrap();
            });
        });
        std::fs::write("benches/out/invert_image-rs.gif", &out).unwrap();
    });

    c.finish();
}

criterion_group!(benches, bench_invert_gif);
criterion_main!(benches);
