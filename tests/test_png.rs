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
