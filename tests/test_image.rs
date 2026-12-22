use ril::prelude::*;
use ril::Error;

#[test]
#[should_panic(expected = "at least one pixel")]
fn test_from_pixels_rejects_empty_input() {
    let _ = Image::<Rgb>::from_pixels(2, []);
}

#[test]
#[should_panic(expected = "at least one pixel")]
fn test_from_paletted_pixels_rejects_empty_input() {
    let _ = Image::<Paletted8<Rgb>>::from_paletted_pixels(2, vec![Rgb::white()], []);
}

#[test]
#[should_panic(expected = "too large")]
fn test_new_rejects_overflowing_dimensions() {
    let _ = Image::new(65_536, 65_536, Luma::new(0));
}

#[test]
#[should_panic(expected = "malformed data")]
fn test_map_data_must_keep_the_length() {
    let _ = Image::new(4, 4, Luma::new(0)).map_data(|mut data| {
        data.truncate(1);
        data
    });
}

#[test]
#[should_panic(expected = "outside of the image")]
fn test_crop_must_be_in_bounds() {
    let _ = Image::new(4, 4, Luma::new(0)).cropped(0, 0, 4, 5);
}

#[test]
fn test_data_accessors() {
    let mut image = Image::from_pixels(2, [1, 2, 3, 4].map(Luma::new));
    image.data_mut()[3] = Luma::new(9);

    assert_eq!(image.data()[3], Luma::new(9));
    assert_eq!(image.into_data(), [1, 2, 3, 9].map(Luma::new));
}

#[test]
fn test_hex_codes_reject_multi_byte_characters() {
    for hex in ["€", "€€", "#€€", "é00", "é0", "€€ab"] {
        assert!(matches!(Rgb::from_hex(hex), Err(Error::InvalidHexCode(_))));
        assert!(matches!(Rgba::from_hex(hex), Err(Error::InvalidHexCode(_))));
    }
}

#[test]
fn test_lines_and_polygons_with_gradients() {
    let (red, blue) = (Rgb::new(255, 0, 0), Rgb::new(0, 0, 255));
    let gradient = || LinearGradient::new().with_colors([red, blue]);

    let mut image = Image::new(32, 32, Rgb::black());
    image.draw(&Line::new((2, 4), (30, 4), gradient()));
    assert_eq!(image.pixel(2, 4), &red);
    assert!(image.pixel(29, 4).b > 200);

    image.draw(&Line::new((1, 8), (28, 20), gradient()));
    image.draw(
        &Polygon::from_vertices([(4, 4), (28, 8), (16, 28)])
            .with_fill(gradient())
            .with_antialiased(true),
    );
    assert_ne!(image.pixel(16, 16), &Rgb::black());
}
