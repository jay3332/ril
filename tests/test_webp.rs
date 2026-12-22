mod test_png;

use ril::encodings::webp::{WebPEncoderOptions, WebPStaticEncoder};
use ril::prelude::*;
use std::time::Duration;
use test_png::COLORS;

#[test]
fn test_static_webp_encode() -> ril::Result<()> {
    let image = Image::from_fn(256, 256, |x, _| Luma(x as u8));

    image.save_inferred("tests/out/webp_encode_output.webp")
}

#[test]
fn test_animated_webp_encode() -> ril::Result<()> {
    let mut seq = ImageSequence::new();

    for color in COLORS {
        seq.push_frame(
            Frame::from_image(Image::new(256, 256, color)).with_delay(Duration::from_millis(100)),
        );
    }

    seq.save_inferred("tests/out/animated_webp_encode_output.webp")
}

#[test]
fn test_static_webp_decode() -> ril::Result<()> {
    let image = Image::<Rgb>::open("tests/sample.webp")?;

    assert_eq!(image.dimensions(), (256, 256));
    assert_eq!(image.pixel(0, 0), &Rgb::new(255, 0, 0));

    Ok(())
}

#[test]
fn test_animated_webp_decode() -> ril::Result<()> {
    let frames = ImageSequence::<Rgb>::open("tests/animated_sample.webp")?
        .collect::<ril::Result<Vec<_>>>()?;
    assert_eq!(frames.len(), COLORS.len());

    for (frame, color) in frames.iter().zip(COLORS) {
        assert_eq!(frame.dimensions(), (256, 256));

        // The sample is lossy, so colors can be slightly off
        let Rgb { r, g, b } = *frame.pixel(0, 0);
        let error = r
            .abs_diff(color.r)
            .max(g.abs_diff(color.g))
            .max(b.abs_diff(color.b));
        assert!(error <= 2, "{:?} != {color:?}", frame.pixel(0, 0));
    }

    Ok(())
}

#[test]
fn test_webp_animation_round_trip() -> ril::Result<()> {
    let delay = std::time::Duration::from_millis(50);
    let sequence = ImageSequence::from_frames(vec![
        Frame::from_image(Image::new(8, 8, Rgb::white())).with_delay(delay),
        Frame::from_image(Image::new(4, 4, Rgb::black()))
            .with_delay(delay * 2)
            .with_offset(2, 4),
    ])
    .looped_exactly(3);
    let mut bytes = Vec::new();
    sequence.encode(ImageFormat::WebP, &mut bytes)?;

    let decoder = ImageSequence::<Rgb>::from_bytes(ImageFormat::WebP, &bytes)?;
    assert_eq!(decoder.len(), 2);
    assert_eq!(decoder.loop_count(), LoopCount::Exactly(3));

    let frames = decoder.collect::<ril::Result<Vec<_>>>()?;
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].pixel(0, 0), &Rgb::white());
    assert_eq!(frames[0].delay(), delay);
    assert_eq!(frames[1].dimensions(), (4, 4));
    assert_eq!(frames[1].offset(), (2, 4));
    assert_eq!(frames[1].delay(), delay * 2);
    assert_eq!(frames[1].pixel(0, 0), &Rgb::black());
    Ok(())
}

#[test]
fn test_webp_sequence_of_static_image() -> ril::Result<()> {
    let mut bytes = Vec::new();
    Image::new(8, 8, Rgb::white()).encode(ImageFormat::WebP, &mut bytes)?;

    let frames = ImageSequence::<Rgb>::from_bytes(ImageFormat::WebP, &bytes)?;
    assert_eq!(frames.count(), 1);
    Ok(())
}

#[test]
fn test_webp_sequence_rejects_garbage() {
    let result = ImageSequence::<Rgb>::from_bytes(ImageFormat::WebP, b"not a webp image");

    assert!(matches!(result, Err(ril::Error::DecodingError(_))));
}

#[test]
fn test_webp_encoder_is_usable_after_a_failed_frame() -> ril::Result<()> {
    use ril::encodings::webp::WebPMuxEncoder;

    let image = Image::new(8, 8, Rgb::white());
    let mut bytes = Vec::new();
    let mut encoder = WebPMuxEncoder::new(&mut bytes, &Frame::from_image(image.clone()))?;
    encoder.add_frame(&image)?;
    // WebP images can be no larger than 16383x16383
    assert!(encoder
        .add_frame(&Image::new(20_000, 1, Rgb::white()))
        .is_err());
    encoder.finish()?;

    let frames = ImageSequence::<Rgb>::from_bytes(ImageFormat::WebP, &bytes)?;
    assert_eq!(frames.count(), 1);
    Ok(())
}

fn encode_with(image: &Image<Rgba>, options: WebPEncoderOptions) -> ril::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let metadata = EncoderMetadata::from(image).with_config(options);
    let mut encoder = WebPStaticEncoder::new(&mut bytes, metadata)?;
    encoder.add_frame(image)?;
    encoder.finish()?;
    Ok(bytes)
}

/// Has every kind of transparency, and different colors where nothing can be seen.
fn translucent_image() -> Image<Rgba> {
    Image::from_fn(97, 61, |x, y| {
        let alpha = (x * 4).saturating_sub(40).min(255) as u8;
        Rgba::new((x * 2) as u8, (y * 3) as u8, 90, alpha)
    })
}

#[test]
fn test_lossless_webp_round_trip() -> ril::Result<()> {
    let image = translucent_image();
    for quality in [0.0, 20.0, 75.0, 100.0] {
        let options = WebPEncoderOptions::new()
            .with_lossless(true)
            .with_quality(quality);
        let bytes = encode_with(&image, options)?;
        let decoded = Image::<Rgba>::from_bytes(ImageFormat::WebP, &bytes)?;
        assert_eq!(decoded.dimensions(), image.dimensions());
        assert!(decoded.data() == image.data(), "{quality}");
    }
    Ok(())
}

#[test]
fn test_lossy_webp_with_transparency() -> ril::Result<()> {
    let image = translucent_image();
    let bytes = encode_with(&image, WebPEncoderOptions::new().with_quality(90.0))?;
    let decoded = Image::<Rgba>::from_bytes(ImageFormat::WebP, &bytes)?;
    assert_eq!(decoded.dimensions(), image.dimensions());
    for (actual, expected) in decoded.data().iter().zip(image.data()) {
        assert_eq!(actual.a, expected.a);
        if expected.a > 128 {
            assert!(
                actual.r.abs_diff(expected.r) < 16,
                "{actual:?} {expected:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn test_webp_rejects_invalid_options() {
    let image = Image::new(4, 4, Rgba::white());
    for quality in [-1.0, 100.5, f32::NAN] {
        let options = WebPEncoderOptions::new().with_quality(quality);
        assert!(encode_with(&image, options).is_err());
    }
}

#[test]
fn test_webp_animation_decodes_as_its_first_frame() -> ril::Result<()> {
    let image = Image::<Rgb>::open("tests/animated_sample.webp")?;
    assert_eq!(image.dimensions(), (256, 256));
    Ok(())
}
