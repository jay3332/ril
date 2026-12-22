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
