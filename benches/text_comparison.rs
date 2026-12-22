use ab_glyph::{Font as _, FontRef};
use criterion::{criterion_group, criterion_main, Criterion};
use ril::prelude::*;
use std::time::Duration;

pub fn bench_text_rendering(c: &mut Criterion) {
    let mut c = c.benchmark_group("text_rendering");
    c.sample_size(10)
        .warm_up_time(Duration::from_millis(1500))
        .measurement_time(Duration::from_secs(10));

    let sample = include_str!("../tests/sample_text.txt");
    let bytes = include_bytes!("../tests/test_font_inter.ttf") as &[u8];

    c.bench_function("text_rendering (ril)", |b| {
        let mut image = Image::new(8192, 128, Rgba::white());
        let font = Font::from_bytes(bytes, 20.0).unwrap();

        b.iter(|| {
            TextSegment::new(&font, sample, Rgba::new(0, 0, 0, 255))
                .with_position(5, 5)
                // This is what imageproc does as well
                .with_overlay_mode(OverlayMode::Merge)
                .draw(&mut image.as_view_mut());
        })
    });

    c.bench_function("text_rendering (image-rs + imageproc)", |b| {
        let mut image = image::RgbaImage::from_pixel(8192, 128, image::Rgba([255, 255, 255, 255]));
        let font = FontRef::try_from_slice(bytes).unwrap();
        // ril specifies the size of an em, while this is the height of the font
        let scale = 20.0 * font.height_unscaled() / font.units_per_em().unwrap();

        b.iter(|| {
            // imageproc does not support multiple lines
            for (line, y) in sample.lines().zip((5..).step_by(24)) {
                imageproc::drawing::draw_text_mut(
                    &mut image,
                    image::Rgba([0, 0, 0, 255]),
                    5,
                    y,
                    scale,
                    &font,
                    line,
                );
            }
        })
    });

    c.finish();
}

criterion_group!(benches, bench_text_rendering);
criterion_main!(benches);
