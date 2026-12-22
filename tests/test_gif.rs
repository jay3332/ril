mod test_png;

use ril::prelude::*;
use std::time::Duration;
use test_png::COLORS;

#[test]
fn test_gif_encode() -> ril::Result<()> {
    let mut seq = ImageSequence::new();

    for color in COLORS {
        seq.push_frame(
            Frame::from_image(Image::new(256, 256, color)).with_delay(Duration::from_millis(100)),
        )
    }

    seq.save_inferred("tests/out/gif_encode_output.gif")?;

    Ok(())
}

#[test]
fn test_gif_decode() -> ril::Result<()> {
    for (frame, ref color) in ImageSequence::<Rgb>::open("tests/sample.gif")?.zip(COLORS) {
        let frame = frame?.into_image();

        assert_eq!(frame.dimensions(), (256, 256));
        assert_eq!(frame.pixel(0, 0), color);
    }

    Ok(())
}

#[test]
fn test_gif_palette_decode() -> ril::Result<()> {
    for (frame, color) in ImageSequence::<Paletted8<Rgb>>::open("tests/sample.gif")?.zip(COLORS) {
        let frame = frame?.into_image();
        assert_eq!(frame.color_at(0, 0), color);
    }

    Ok(())
}

/// Encodes a 4x4 GIF where the second frame only covers the 2x2 square in the middle.
fn partial_gif(repeat: Option<gif::Repeat>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = gif::Encoder::new(&mut out, 4, 4, &[0, 0, 0, 255, 0, 0]).unwrap();
    if let Some(repeat) = repeat {
        encoder.set_repeat(repeat).unwrap();
    }

    let first = gif::Frame::from_indexed_pixels(4, 4, vec![0; 16], None);
    encoder.write_frame(&first).unwrap();

    let mut second = gif::Frame::from_indexed_pixels(2, 2, vec![1; 4], None);
    (second.left, second.top) = (1, 2);
    encoder.write_frame(&second).unwrap();

    drop(encoder);
    out
}

#[test]
fn test_gif_frame_offset_round_trip() -> ril::Result<()> {
    let original = partial_gif(None);
    let sequence =
        ImageSequence::<Rgb>::from_bytes(ImageFormat::Gif, &original)?.into_sequence()?;

    let mut encoded = Vec::new();
    sequence.encode(ImageFormat::Gif, &mut encoded)?;

    for bytes in [original, encoded] {
        let frames = ImageSequence::<Rgb>::from_bytes(ImageFormat::Gif, &bytes)?
            .collect::<ril::Result<Vec<_>>>()?;

        assert_eq!(frames[0].dimensions(), (4, 4));
        assert_eq!(frames[0].offset(), (0, 0));
        assert_eq!(frames[1].dimensions(), (2, 2));
        assert_eq!(frames[1].offset(), (1, 2));
        assert_eq!(frames[1].pixel(0, 0), &Rgb::new(255, 0, 0));
    }
    Ok(())
}

#[test]
fn test_gif_loop_count() -> ril::Result<()> {
    for (repeat, expected) in [
        (None, LoopCount::Exactly(1)),
        (Some(gif::Repeat::Finite(3)), LoopCount::Exactly(3)),
        (Some(gif::Repeat::Infinite), LoopCount::Infinite),
    ] {
        let bytes = partial_gif(repeat);
        let decoder = ImageSequence::<Rgb>::from_bytes(ImageFormat::Gif, &bytes)?;
        assert_eq!(decoder.loop_count(), expected);
    }
    Ok(())
}

#[test]
fn test_gif_rejects_oversized_images() {
    let result = Image::new(70_000, 1, Rgb::black()).encode(ImageFormat::Gif, &mut Vec::new());

    assert!(matches!(result, Err(ril::Error::EncodingError(_))));
}

#[test]
fn test_few_colors_are_lossless() -> ril::Result<()> {
    let transparent = Rgba::new(3, 2, 1, 0);
    let image = Image::from_fn(40, 30, |x, y| {
        if (x + y) % 9 == 0 {
            transparent
        } else {
            Rgba::new((x * 6) as u8, 255 - (y / 6) as u8, 0, 255)
        }
    });

    let mut bytes = Vec::new();
    image.encode(ImageFormat::Gif, &mut bytes)?;
    let decoded = Image::<Rgba>::from_bytes(ImageFormat::Gif, &bytes)?;
    assert_eq!(decoded.data(), image.data());

    Ok(())
}
