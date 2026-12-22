use ril::colors::*;
use ril::prelude::*;
use std::time::Duration;

pub const COLORS: [Rgb; 12] = [
    Rgb::new(255, 0, 0),
    Rgb::new(255, 128, 0),
    Rgb::new(255, 255, 0),
    Rgb::new(128, 255, 0),
    Rgb::new(0, 255, 0),
    Rgb::new(0, 255, 128),
    Rgb::new(0, 255, 255),
    Rgb::new(0, 128, 255),
    Rgb::new(0, 0, 255),
    Rgb::new(128, 0, 255),
    Rgb::new(255, 0, 255),
    Rgb::new(255, 0, 128),
];

#[test]
fn test_static_png() -> ril::Result<()> {
    let image = Image::<Rgb>::open("tests/sample.png")?;
    assert_eq!(image.dimensions(), (1024, 1024));

    image.save_inferred("tests/out/png_encode_output.png")
}

#[test]
fn test_png_gradient() -> ril::Result<()> {
    Image::from_fill(200, 200, LinearGradient::from_iter([RED, YELLOW, BLUE]))
        .save_inferred("tests/out/png_gradient_output.png")
}

#[test]
fn test_animated_png_encode() -> ril::Result<()> {
    let mut seq = ImageSequence::new();

    for color in COLORS.into_iter() {
        seq.push_frame(
            Frame::from_image(Image::new(256, 256, color)).with_delay(Duration::from_millis(100)),
        )
    }

    seq.save_inferred("tests/out/apng_encode_output.png")
}

#[test]
fn test_animated_png_decode() -> ril::Result<()> {
    for (frame, ref color) in ImageSequence::<Rgb>::open("tests/apng_sample.png")?.zip(COLORS) {
        let frame = frame?.into_image();

        assert_eq!(frame.dimensions(), (256, 256));
        assert_eq!(frame.pixel(0, 0), color);
    }

    Ok(())
}

#[test]
fn test_paletted_png_encode() -> ril::Result<()> {
    let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
        2,
        vec![Rgb::white(), Rgb::black()],
        vec![0, 1, 1, 0, 1, 0, 0, 1, 1, 0],
    );
    // palette mutation test
    let palette = image
        .palette_mut()
        .expect("palette was not registered properly");
    palette[0] = Rgb::new(128, 128, 128);

    assert_eq!(image.color_at(0, 0), Rgb::new(128, 128, 128));
    assert_eq!(image.color_at(1, 0), Rgb::new(0, 0, 0));

    image.save_inferred("tests/out/png_palette_encode_output.png")
}

#[test]
fn test_paletted_png_decode() -> ril::Result<()> {
    let image = Image::<Paletted8<Rgb>>::open("tests/palette_sample.png")?;
    assert_eq!(image.dimensions(), (150, 200));
    assert_eq!(image.color_at(0, 0), Rgb::black());
    assert_eq!(image.color_at(100, 100), Rgb::new(200, 8, 8));

    Ok(())
}

#[test]
fn test_palette_mutation() -> ril::Result<()> {
    let mut image = Image::<Paletted8<Rgb>>::open("tests/palette_sample.png")?;
    let palette = image
        .palette_mut()
        .expect("palette was not registered properly");
    palette[0] = Rgb::white();

    assert_eq!(image.color_at(0, 0), Rgb::white());
    image.save_inferred("tests/out/png_palette_mutation_output.png")
}

#[test]
fn test_gh_17() -> ril::Result<()> {
    let mut image = Image::<Rgba>::open("tests/sample.png")?;
    let (width, height) = image.dimensions();

    let vertices = vec![(50, 0), (100, 25), (100, 75), (50, 100), (0, 75), (0, 25)];

    let border = Border::<Luma>::new(Luma(255), 1);
    let hexagon = Polygon::from_vertices(vertices)
        .with_fill(Luma(255))
        .with_border(border);

    let mut mask = Image::new(width, height, Luma(0));

    mask.draw(&hexagon);
    image.mask_alpha(&mask);
    image.save_inferred("tests/out/gh_17.png")
}

fn encode_png(
    (width, height): (u32, u32),
    color: png::ColorType,
    depth: png::BitDepth,
    palette: Option<(&[u8], &[u8])>,
    data: &[u8],
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    encoder.set_depth(depth);
    if let Some((palette, transparency)) = palette {
        encoder.set_palette(palette.to_vec());
        encoder.set_trns(transparency.to_vec());
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    out
}

#[test]
fn test_png_decode_16_bit() -> ril::Result<()> {
    let bytes = encode_png(
        (1, 1),
        png::ColorType::Rgb,
        png::BitDepth::Sixteen,
        None,
        &[0x80, 0x00, 0x40, 0x00, 0xFF, 0xFF],
    );
    let image = Image::<Rgb>::from_bytes(ImageFormat::Png, bytes)?;

    assert_eq!(image.data(), [Rgb::new(128, 64, 255)]);
    Ok(())
}

#[test]
fn test_png_decode_small_grayscale_depths() -> ril::Result<()> {
    // The width is not a multiple of 8, so that rows end with padding
    let bytes = encode_png(
        (3, 2),
        png::ColorType::Grayscale,
        png::BitDepth::One,
        None,
        &[0b1010_0000, 0b0110_0000],
    );
    let expected = [255, 0, 255, 0, 255, 255];

    let image = Image::<Luma>::from_bytes(ImageFormat::Png, &bytes)?;
    assert_eq!(image.data(), expected.map(Luma::new));
    let image = Image::<BitPixel>::from_bytes(ImageFormat::Png, &bytes)?;
    assert_eq!(image.data(), expected.map(|v| BitPixel::new(v > 0)));

    let bytes = encode_png(
        (5, 1),
        png::ColorType::Grayscale,
        png::BitDepth::Two,
        None,
        &[0b0001_1011, 0b1100_0000],
    );
    let image = Image::<Luma>::from_bytes(ImageFormat::Png, bytes)?;
    assert_eq!(image.data(), [0, 85, 170, 255, 255].map(Luma::new));
    Ok(())
}

#[test]
fn test_png_decode_small_palette_depths() -> ril::Result<()> {
    let (red, green) = (Rgb::new(255, 0, 0), Rgb::new(0, 255, 0));
    let palette: (&[u8], &[u8]) = (&[255, 0, 0, 0, 255, 0], &[]);

    for (depth, data) in [
        (png::BitDepth::One, [0b0110_0000, 0b1000_0000]),
        (png::BitDepth::Two, [0b0001_0100, 0b0100_0000]),
    ] {
        let bytes = encode_png((3, 2), png::ColorType::Indexed, depth, Some(palette), &data);
        let expected = [red, green, green, green, red, red];

        let image = Image::<Rgb>::from_bytes(ImageFormat::Png, &bytes)?;
        assert_eq!(image.data(), expected);
        let image = Image::<Paletted8<Rgb>>::from_bytes(ImageFormat::Png, &bytes)?;
        assert!(image.resolved_colors().eq(expected));
    }
    Ok(())
}

#[test]
fn test_png_decode_short_transparency_chunk() -> ril::Result<()> {
    let bytes = encode_png(
        (2, 1),
        png::ColorType::Indexed,
        png::BitDepth::Eight,
        Some((&[255, 0, 0, 0, 255, 0], &[0])),
        &[0, 1],
    );
    let image = Image::<Rgba>::from_bytes(ImageFormat::Png, bytes)?;

    assert_eq!(
        image.data(),
        [Rgba::new(255, 0, 0, 0), Rgba::new(0, 255, 0, 255)]
    );
    Ok(())
}

#[test]
fn test_png_decode_into_paletted_requires_a_palette() {
    let mut bytes = Vec::new();
    Image::new(2, 2, Rgb::white())
        .encode(ImageFormat::Png, &mut bytes)
        .unwrap();
    let result = Image::<Paletted8<Rgb>>::from_bytes(ImageFormat::Png, bytes);

    assert!(matches!(result, Err(ril::Error::UnsupportedColorType)));
}

#[test]
fn test_png_bit_pixel_round_trip() -> ril::Result<()> {
    let image = Image::from_fn(11, 3, |x, y| BitPixel::new((x + y) % 3 == 0));
    let mut bytes = Vec::new();
    image.encode(ImageFormat::Png, &mut bytes)?;

    let decoded = Image::<BitPixel>::from_bytes(ImageFormat::Png, bytes)?;
    assert_eq!(decoded.data(), image.data());
    Ok(())
}

#[test]
fn test_apng_partial_frames_round_trip() -> ril::Result<()> {
    let small = Image::from_pixels(2, [1, 2, 3, 4].map(Luma::new));
    let sequence = ImageSequence::from_frames(vec![
        Frame::from_image(Image::new(4, 4, Luma::new(9))),
        Frame::from_image(small.clone()).with_offset(1, 2),
        // Full size again, so the dimensions of the previous frame must not stick
        Frame::from_image(Image::new(4, 4, Luma::new(7))),
    ]);
    let mut bytes = Vec::new();
    sequence.encode(ImageFormat::Png, &mut bytes)?;

    let frames = ImageSequence::<Luma>::from_bytes(ImageFormat::Png, &bytes)?
        .collect::<ril::Result<Vec<_>>>()?;
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[1].offset(), (1, 2));
    assert_eq!(frames[1].data(), small.data());
    assert_eq!(frames[2].offset(), (0, 0));
    assert_eq!(frames[2].dimensions(), (4, 4));
    Ok(())
}

#[test]
fn test_apng_zero_delay_denominator() -> ril::Result<()> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 1, 1);
    encoder.set_animated(1, 0).unwrap();
    encoder.set_frame_delay(5, 0).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0]).unwrap();
    writer.finish().unwrap();

    let mut frames = ImageSequence::<Luma>::from_bytes(ImageFormat::Png, &bytes)?;
    assert_eq!(
        frames.next().unwrap()?.delay(),
        std::time::Duration::from_millis(50)
    );
    Ok(())
}

#[test]
fn test_apng_rejects_differing_palettes() {
    let frame = |color| {
        Frame::from_image(Image::<Paletted8<Rgb>>::from_paletted_pixels(
            1,
            vec![color],
            [0],
        ))
    };
    let sequence = ImageSequence::from_frames(vec![frame(Rgb::white()), frame(Rgb::black())]);
    let result = sequence.encode(ImageFormat::Png, &mut Vec::new());

    assert!(matches!(result, Err(ril::Error::EncodingError(_))));
}
