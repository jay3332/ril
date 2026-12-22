use ril::prelude::*;

fn sample() -> Image<Rgb> {
    Image::from_fn(7, 5, |x, y| Rgb::new(x as u8, y as u8, 0))
}

#[test]
fn test_view_pixels() {
    let image = sample();
    let view = image.view(2, 1, 6, 4);

    assert_eq!(view.dimensions(), (4, 3));
    assert_eq!(view.pixel(0, 0), image.pixel(2, 1));
    assert_eq!(view.pixel(3, 2), image.pixel(5, 3));
    // These exist in the image, but not in the view
    assert_eq!(view.get_pixel(4, 0), None);
    assert_eq!(view.get_pixel(0, 3), None);

    assert_eq!(view.rows().len(), 3);
    assert!(view.rows().zip(0..).all(|(row, y)| row == view.row(y)));

    let cropped = image.clone().cropped(2, 1, 6, 4);
    assert_eq!(view.to_image().data(), cropped.data());
    assert_eq!(view.data(), cropped.data());
    assert_eq!(image.as_view().data(), image.data());

    // Views of views are relative to the view
    let nested = view.view(1, 1, 3, 3);
    assert_eq!(nested.pixel(1, 1), image.pixel(4, 3));
    assert_eq!(nested.rows().count(), 2);
}

#[test]
fn test_view_bounds() {
    let mut image = sample();

    assert!(image.get_view(0, 0, 7, 5).is_some());
    assert!(image.get_view(6, 4, 7, 5).is_some());
    for (x1, y1, x2, y2) in [
        (0, 0, 8, 5),
        (0, 0, 7, 6),
        (3, 0, 3, 5),
        (0, 4, 7, 4),
        (4, 0, 3, 5),
        (0, 0, u32::MAX, u32::MAX),
    ] {
        assert!(image.get_view(x1, y1, x2, y2).is_none());
        assert!(image.get_view_mut(x1, y1, x2, y2).is_none());
    }

    // The bounds of a view are not the bounds of the image
    assert!(image.view(1, 1, 3, 3).get_view(0, 0, 3, 2).is_none());
}

#[test]
#[should_panic(expected = "outside of the image with dimensions (7, 5)")]
fn test_view_out_of_bounds_panics() {
    let _ = sample().view(1, 1, 8, 2);
}

#[test]
fn test_view_mut_only_changes_the_view() {
    let original = sample();
    let white = Rgb::white();
    let inside = |x, y| (2..6).contains(&x) && (1..4).contains(&y);

    let mut image = original.clone();
    let mut view = image.view_mut(2, 1, 6, 4);
    view.fill(white);
    view.overlay_pixel(4, 0, white);
    view.overlay_pixel(0, 3, white);
    let expected = Image::from_fn(7, 5, |x, y| {
        if inside(x, y) {
            white
        } else {
            *original.pixel(x, y)
        }
    });
    assert_eq!(image.data(), expected.data());

    let mut image = original.clone();
    let mut view = image.view_mut(2, 1, 6, 4);
    view.mirror();
    view.flip();
    let expected = Image::from_fn(7, 5, |x, y| {
        if inside(x, y) {
            *original.pixel(7 - x, 4 - y)
        } else {
            *original.pixel(x, y)
        }
    });
    assert_eq!(image.data(), expected.data());
}

#[test]
fn test_split_view() {
    let mut image = sample();
    let (mut top, mut bottom) = image.view_mut(1, 0, 6, 5).split_at_row(2);

    assert_eq!(top.dimensions(), (5, 2));
    assert_eq!(bottom.dimensions(), (5, 3));
    assert_eq!(top.rows().len(), 2);
    assert_eq!(bottom.pixel(0, 0), &Rgb::new(1, 2, 0));

    top.fill(Rgb::black());
    bottom.set_pixel(4, 2, Rgb::white());
    assert_eq!(image.pixel(5, 1), &Rgb::black());
    assert_eq!(image.pixel(6, 1), &Rgb::new(6, 1, 0));
    assert_eq!(image.pixel(5, 4), &Rgb::white());
}

#[test]
fn test_view_of_paletted_image() {
    let palette = vec![Rgb::black(), Rgb::white()];
    let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(2, palette, [0, 1, 1, 0]);

    let view = image.view(1, 0, 2, 2);
    assert_eq!(view.color_at(0, 0), Rgb::white());
    assert_eq!(view.color_at(0, 1), Rgb::black());
    assert!(view.to_image().shares_palette_with(&image));
}

/// Draws on a view, and makes sure that the result is the same as drawing on a separate image which
/// is then pasted.
fn check_draw(entity: &dyn Draw<Rgb>) {
    let original = sample();

    let mut expected = original.clone();
    let mut part = original.view(2, 1, 6, 4).to_image();
    part.draw(entity);
    for (x, y) in (0..4).flat_map(|x| (0..3).map(move |y| (x, y))) {
        expected.set_pixel(x + 2, y + 1, *part.pixel(x, y));
    }

    let mut image = original.clone();
    image.view_mut(2, 1, 6, 4).draw(entity);
    assert_eq!(image.data(), expected.data());
    assert_ne!(image.data(), original.data());
}

#[test]
fn test_drawing_on_views_is_relative_and_cut_off() {
    let white = Rgb::white();
    let gradient = LinearGradient::new().with_colors([Rgb::black(), white]);

    // All of these extend outside of the view
    check_draw(&Rectangle::at(1, 1).with_size(9, 9).with_fill(white));
    check_draw(&Rectangle::at(1, 0).with_size(9, 9).with_fill(gradient));
    check_draw(&Ellipse::<Rgb>::circle(2, 2, 2).with_border(Border::new(white, 1)));
    check_draw(&Ellipse::circle(1, 1, 5).with_fill(white));
    check_draw(&Line::new((0, 0), (8, 8), white).with_antialiased(true));
    check_draw(&Paste::new(&sample()).with_position(2, 1));
}

#[test]
fn test_views_as_sources() {
    let source = sample();
    let view = source.view(1, 1, 4, 4);
    let copy = view.to_image();
    let mask = Image::from_fn(9, 9, |x, y| BitPixel::new((x + y) % 2 == 0));
    let mask_view = mask.view(2, 3, 5, 6);
    let base = Image::new(6, 6, Rgb::white());

    let mut pasted = base.clone();
    pasted.paste(2, 2, view);
    assert_eq!(
        pasted.data(),
        base.clone()
            .with(&Paste::new(&copy).with_position(2, 2))
            .data()
    );
    assert_eq!(pasted.pixel(2, 2), source.pixel(1, 1));

    let mut masked = base.clone();
    masked.paste_with_mask(2, 2, view, mask_view);
    let mut expected = base.clone();
    expected.paste_with_mask(2, 2, &copy, &mask_view.to_image());
    assert_eq!(masked.data(), expected.data());
    assert_ne!(masked.data(), pasted.data());

    let rectangle = Rectangle::at(0, 0).with_size(3, 3).with_fill(view);
    assert_eq!(
        base.clone().with(&rectangle).view(0, 0, 3, 3).data(),
        copy.data()
    );

    // Frames can be used as well
    let mut image = base;
    image.paste(0, 0, &Frame::from_image(copy));
    assert_eq!(image.pixel(0, 0), source.pixel(1, 1));
}

#[test]
fn test_encoding_views() -> ril::Result<()> {
    fn check<P: Pixel>(image: &Image<P>) -> ril::Result<()> {
        let view = image.view(3, 1, 12, 9);
        let copy = view.to_image();

        for format in [
            ImageFormat::Png,
            ImageFormat::Gif,
            ImageFormat::Jpeg,
            ImageFormat::WebP,
        ] {
            let (mut actual, mut expected) = (Vec::new(), Vec::new());
            view.encode(format, &mut actual)?;
            copy.encode(format, &mut expected)?;
            assert_eq!(actual, expected, "{format}");
        }
        Ok(())
    }

    let image = Image::from_fn(17, 11, |x, y| Rgb::new(x as u8 * 9, y as u8 * 9, 0));
    check(&image)?;
    check(&image.clone().convert::<Rgba>())?;
    check(&image.clone().convert::<Luma>())?;
    check(&Image::<Paletted8<Rgb>>::from(image))
}

#[test]
#[cfg(feature = "resize")]
fn test_resizing_views() {
    let image = Image::from_fn(17, 11, |x, y| Rgb::new(x as u8 * 9, y as u8 * 9, 0));
    let view = image.view(3, 1, 12, 9);

    for algorithm in [
        ResizeAlgorithm::Nearest,
        ResizeAlgorithm::Bicubic,
        ResizeAlgorithm::Tile,
    ] {
        let resized = view.resized(20, 5, algorithm);
        assert_eq!(resized.dimensions(), (20, 5));
        let expected = view.to_image().resized(20, 5, algorithm);
        assert_eq!(resized.data(), expected.data());

        let transparent = image.clone().convert::<Rgba>();
        let resized = transparent.view(3, 1, 12, 9).resized(20, 5, algorithm);
        assert_eq!(resized.data(), expected.convert::<Rgba>().data());
    }
}

#[test]
fn test_pixel_slices_as_bytes() {
    fn check<P: Pixel>(pixels: &[P]) {
        let expected = pixels.iter().flat_map(P::as_bytes).collect::<Vec<_>>();
        assert_eq!(*P::slice_as_bytes(pixels), expected);
        assert!(P::slice_as_bytes(&[]).is_empty());
    }

    check(&[Luma::new(1), Luma::new(200)]);
    check(&[Rgb::new(1, 2, 3), Rgb::new(4, 5, 6)]);
    check(&[Rgba::new(1, 2, 3, 4), Rgba::new(5, 6, 7, 8)]);
    check(&[Paletted8::<Rgb>::new(7), Paletted8::new(9)]);
    check(&[BitPixel::on(), BitPixel::off()]);
    check(&[Dynamic::Luma(Luma::new(1)), Dynamic::Rgb(Rgb::new(2, 3, 4))]);
}
