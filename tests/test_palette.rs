//! Tests for paletted images: color resolution, palette-native operations, and resolution
//! policies for operations that can introduce new colors.

use ril::prelude::*;

fn sample() -> Image<Paletted8<Rgb>> {
    Image::from_paletted_pixels(
        2,
        vec![Rgb::white(), Rgb::black()],
        [0, 1, 1, 0, 0, 1, 1, 0],
    )
}

#[test]
fn test_pixel_is_one_byte() {
    assert_eq!(std::mem::size_of::<Paletted8<Rgb>>(), 1);
    assert_eq!(std::mem::size_of::<Paletted8<Rgba>>(), 1);
    // The index buffer costs exactly one byte per pixel, palette excluded.
    assert_eq!(std::mem::size_of_val(sample().data()), 8);
}

#[test]
fn test_color_resolution() {
    let image = sample();

    assert_eq!(image.color_at(0, 0), Rgb::white());
    assert_eq!(image.color_at(1, 0), Rgb::black());
    assert_eq!(image.get_color(9, 9), None);

    let resolved = image.resolved(1, 0);
    assert_eq!(resolved.index(), 1);
    assert_eq!(resolved.color(), Rgb::black());
    assert_eq!(resolved.r, 0);

    assert_eq!(image.resolved_pixels().count(), 8);
    assert_eq!(
        image.resolved_colors().take(2).collect::<Vec<_>>(),
        vec![Rgb::white(), Rgb::black()],
    );
}

#[test]
fn test_invert_rewrites_palette_not_indices() {
    let mut image = sample();
    let indices_before = image.data().to_vec();

    image.invert();

    assert_eq!(
        image.data(),
        indices_before,
        "inverting a paletted image must not touch the index buffer",
    );
    assert_eq!(image.palette().unwrap(), &[Rgb::black(), Rgb::white()]);
    assert_eq!(image.color_at(0, 0), Rgb::black());
    assert_eq!(image.color_at(1, 0), Rgb::white());
}

#[test]
fn test_brighten_darken_and_hue_rotate_operate_on_palette() {
    let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
        1,
        vec![Rgb::new(10, 20, 30), Rgb::new(200, 210, 220)],
        [0, 1],
    );

    image.brighten(10);
    assert_eq!(image.palette().unwrap()[0], Rgb::new(20, 30, 40));

    image.darken(5);
    assert_eq!(image.palette().unwrap()[0], Rgb::new(15, 25, 35));

    // Saturating, not wrapping.
    image.brighten(100);
    assert_eq!(image.palette().unwrap()[1], Rgb::new(255, 255, 255));

    // A full rotation is a no-op, and it must go through the palette rather than panic.
    let before = image.palette().unwrap().to_vec();
    image.hue_rotate(360);
    assert_eq!(image.palette().unwrap(), before.as_slice());
}

#[test]
fn test_palette_is_shared_until_mutated() {
    let image = sample();
    let clone = image.clone();

    assert!(
        image.shares_palette_with(&clone),
        "cloning must share the palette rather than copy it",
    );

    let mut mutated = clone;
    mutated.palette_mut().unwrap()[0] = Rgb::new(1, 2, 3);

    assert!(
        !image.shares_palette_with(&mutated),
        "mutating a shared palette must copy it first",
    );
    assert_eq!(image.color_at(0, 0), Rgb::white(), "the original is intact");
    assert_eq!(mutated.color_at(0, 0), Rgb::new(1, 2, 3));
}

#[test]
fn test_set_palette_shares_allocation() {
    let image = sample();
    let mut other = Image::<Paletted8<Rgb>>::from_paletted_pixels(1, vec![Rgb::black()], [0]);

    other.set_palette(image.palette_arc().unwrap().clone());

    assert!(other.shares_palette_with(&image));
    assert_eq!(other.color_at(0, 0), Rgb::white());
}

#[test]
fn test_resolver_policies() -> ril::Result<()> {
    let mut image = sample();

    // Nearest snaps to the closest existing entry and leaves the palette alone.
    image.set_color(0, 0, Rgb::new(250, 250, 250), PaletteResolver::Nearest)?;
    assert_eq!(image.color_at(0, 0), Rgb::white());
    assert_eq!(image.palette().unwrap().len(), 2);

    // Grow appends.
    image.set_color(0, 0, Rgb::new(250, 250, 250), PaletteResolver::Grow)?;
    assert_eq!(image.color_at(0, 0), Rgb::new(250, 250, 250));
    assert_eq!(image.palette().unwrap().len(), 3);

    // Strict rejects anything not already present.
    let result = image.set_color(0, 0, Rgb::new(7, 7, 7), PaletteResolver::Strict);
    assert!(matches!(result, Err(ril::Error::ColorNotInPalette)));

    Ok(())
}

#[test]
fn test_nearest_needs_something_to_snap_to() {
    let mut empty = Image::new(2, 2, Paletted8::<Rgb>::new(0));
    assert!(empty.palette().is_none());

    // An empty palette has no closest color, so Nearest reports rather than inventing one.
    let result = empty.set_color(0, 0, Rgb::white(), PaletteResolver::Nearest);
    assert!(matches!(result, Err(ril::Error::ColorNotInPalette)));

    // Grow is the way to build a palette up from nothing.
    empty
        .set_color(0, 0, Rgb::white(), PaletteResolver::Grow)
        .unwrap();
    assert_eq!(empty.color_at(0, 0), Rgb::white());
}

#[test]
fn test_resolution_keeps_sharing_when_palette_is_untouched() -> ril::Result<()> {
    let image = sample();
    let mut edited = image.clone();

    // Nearest cannot change the palette, so the shared allocation must survive.
    edited.set_color(0, 0, Rgb::new(250, 250, 250), PaletteResolver::Nearest)?;
    assert!(edited.shares_palette_with(&image));

    edited.edit_colors(PaletteResolver::Nearest, |image| {
        image.draw(&Rectangle::at(0, 0).with_size(1, 1).with_fill(Rgb::black()));
    })?;
    assert!(edited.shares_palette_with(&image));

    // Growing does change it, so at that point the two must part ways.
    edited.set_color(0, 0, Rgb::new(7, 7, 7), PaletteResolver::Grow)?;
    assert!(!edited.shares_palette_with(&image));

    Ok(())
}

#[test]
fn test_edit_colors_draws_through_the_palette() -> ril::Result<()> {
    let mut image =
        Image::<Paletted8<Rgb>>::from_paletted_pixels(4, vec![Rgb::white(), Rgb::black()], [0; 16]);

    image.edit_colors(PaletteResolver::Nearest, |image| {
        image.draw(&Rectangle::at(1, 1).with_size(2, 2).with_fill(Rgb::black()));
    })?;

    assert_eq!(image.color_at(1, 1), Rgb::black());
    assert_eq!(image.color_at(2, 2), Rgb::black());
    assert_eq!(image.color_at(0, 0), Rgb::white());
    assert_eq!(image.palette().unwrap().len(), 2);

    Ok(())
}

#[test]
fn test_edit_colors_tracks_dimension_changes() -> ril::Result<()> {
    let mut image = sample();

    image.edit_colors(PaletteResolver::Nearest, |image| image.crop(0, 0, 1, 2))?;

    assert_eq!(image.dimensions(), (1, 2));
    assert_eq!(image.data().len(), 2);
    assert_eq!(image.color_at(0, 0), Rgb::white());

    Ok(())
}

#[test]
fn test_edit_colors_leaves_image_untouched_on_strict_failure() {
    let mut image = sample();
    let before = image.data().to_vec();

    let result = image.edit_colors(PaletteResolver::Strict, |image| {
        image.draw(
            &Rectangle::at(0, 0)
                .with_size(1, 1)
                .with_fill(Rgb::new(9, 9, 9)),
        );
    });

    assert!(matches!(result, Err(ril::Error::ColorNotInPalette)));
    assert_eq!(image.data(), before);
    assert_eq!(image.palette().unwrap().len(), 2);
}

#[test]
fn test_used_colors_and_shrink() {
    let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
        2,
        vec![
            Rgb::white(),
            Rgb::new(1, 2, 3),
            Rgb::black(),
            Rgb::new(255, 0, 0),
        ],
        [0, 2, 2, 0],
    );

    assert_eq!(image.used_colors(), 2);

    image.shrink_palette();

    assert_eq!(image.palette().unwrap(), &[Rgb::white(), Rgb::black()]);
    assert_eq!(image.color_at(0, 0), Rgb::white());
    assert_eq!(image.color_at(1, 0), Rgb::black());
    assert_eq!(image.used_colors(), 2);
}

#[test]
fn test_truncate_palette_keeps_middle_gaps() {
    let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
        2,
        vec![
            Rgb::white(),
            Rgb::new(1, 2, 3),
            Rgb::black(),
            Rgb::new(255, 0, 0),
        ],
        [0, 2, 2, 0],
    );

    image.truncate_palette();

    // Only the trailing unused entry is dropped; index 1 stays so indices need no rewrite.
    assert_eq!(image.palette().unwrap().len(), 3);
    assert_eq!(image.color_at(1, 0), Rgb::black());
}

#[test]
fn test_quantize_round_trip() {
    let original = Image::from_fn(8, 8, |x, y| Rgb::new(x as u8 * 8, y as u8 * 8, 0));

    let paletted: Image<Paletted8<Rgb>> = original.clone().quantize(255);
    assert!(paletted.palette().is_some());
    assert!(
        paletted.palette().unwrap().len() <= 64,
        "an 8x8 image should not carry a 255-entry palette, got {}",
        paletted.palette().unwrap().len(),
    );

    let flattened = paletted.flatten_palette();
    assert_eq!(flattened.dimensions(), original.dimensions());
    assert_eq!(flattened.pixel(0, 0), original.pixel(0, 0));
}

#[test]
fn test_transparency_survives_nearest_resolution() -> ril::Result<()> {
    let mut image = Image::<Paletted8<Rgba>>::from_paletted_pixels(
        2,
        vec![Rgba::new(0, 0, 0, 0), Rgba::new(1, 1, 1, 255)],
        [0, 1, 1, 0],
    );

    // A transparent color must not snap to the near-identical opaque entry.
    image.set_color(0, 0, Rgba::new(2, 2, 2, 0), PaletteResolver::Nearest)?;
    assert_eq!(image.color_at(0, 0).a, 0);

    Ok(())
}

#[test]
fn test_encode_paletted_in_every_format() -> ril::Result<()> {
    let (red, blue) = (Rgb::new(255, 0, 0), Rgb::new(0, 0, 255));
    let indices = (0..256).map(|i| u8::from(i % 16 >= 8)).collect::<Vec<_>>();
    let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(16, vec![red, blue], indices);
    let close =
        |a: Rgb, b: Rgb| a.r.abs_diff(b.r) < 24 && a.g.abs_diff(b.g) < 24 && a.b.abs_diff(b.b) < 24;

    for format in [
        ImageFormat::Png,
        ImageFormat::Gif,
        ImageFormat::Jpeg,
        ImageFormat::WebP,
    ] {
        let mut bytes = Vec::new();
        image.encode(format, &mut bytes)?;
        let decoded = Image::<Rgb>::from_bytes(format, bytes)?;

        assert!(close(*decoded.pixel(1, 8), red), "{format}");
        assert!(close(*decoded.pixel(14, 8), blue), "{format}");
    }
    Ok(())
}

#[test]
fn test_resize_paletted_in_color_space() {
    // The index halfway between red and blue is green, which must not appear
    let palette = vec![
        Rgb::new(255, 0, 0),
        Rgb::new(0, 255, 0),
        Rgb::new(0, 0, 255),
        Rgb::new(128, 0, 128),
    ];
    let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(2, palette, [0, 2]).resized(
        9,
        1,
        ResizeAlgorithm::Bilinear,
    );

    let indices = image.data().iter().map(|p| p.index()).collect::<Vec<_>>();
    assert_eq!((indices[0], indices[4], indices[8]), (0, 3, 2));
    assert!(!indices.contains(&1));
}

#[test]
fn test_convert_to_paletted_with_many_colors() {
    let image = Image::from_fn(32, 32, |x, y| Rgb::new(x as u8 * 8, y as u8 * 8, 0));
    let paletted = Image::<Paletted8<Rgb>>::from(image.clone());
    assert!(paletted.palette().unwrap().len() <= 256);

    // Equivalent to quantizing explicitly
    let (palette, indices) = ril::quantize::Quantizer::new()
        .quantize(image.data())
        .unwrap();
    assert_eq!(paletted.palette().unwrap(), palette);
    assert!(paletted.data().iter().map(|p| p.index()).eq(indices));
}

#[test]
fn test_quantize_is_lossless_with_few_unique_colors() -> ril::Result<()> {
    // Only 4 colors, but neighboring pixels are always different
    let image = Image::from_fn(64, 64, |x, y| Rgb::new((x % 2) as u8, (y % 2) as u8, 7));
    let (palette, indices) = ril::quantize::Quantizer::new().quantize(image.data())?;

    assert_eq!(palette.len(), 4);
    assert!(indices
        .iter()
        .zip(image.data())
        .all(|(&index, color)| palette[index as usize] == *color));
    Ok(())
}
