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
fn test_untrusted_input_never_panics() {
    for bytes in [
        b"".as_slice(),
        b"BM",
        b"BM0000000000",
        b"II*\0",
        b"II*\0\0\0\0\0\0\0\0\0",
        b"GIF",
        b"GIF89a",
        b"\xFF\xD8\xFF",
        b"\x89PNG\r\n\x1A\n",
        b"RIFF\0\0\0\0WEBP",
    ] {
        assert!(Image::<Rgb>::from_bytes_inferred(bytes).is_err());
        assert!(Image::<Rgb>::from_read_inferred(bytes).is_err());
        assert!(ImageSequence::<Rgb>::from_bytes_inferred(bytes)
            .and_then(|frames| frames.into_sequence())
            .is_err());
    }

    assert!(matches!(
        Image::<Rgb>::from_bytes_inferred(b"BM0000000000"),
        Err(Error::UnsupportedFormat(ImageFormat::Bmp))
    ));
}

#[test]
fn test_from_read_inferred_handles_short_reads() -> ril::Result<()> {
    /// Yields a single byte per read, like a slow socket could.
    struct Trickle<'a>(&'a [u8]);

    impl std::io::Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let len = buf.len().min(1);
            self.0.read(&mut buf[..len])
        }
    }

    let mut bytes = Vec::new();
    Image::new(4, 4, Rgb::white()).encode(ImageFormat::Png, &mut bytes)?;

    let image = Image::<Rgb>::from_read_inferred(Trickle(&bytes))?;
    assert_eq!(image.dimensions(), (4, 4));
    let sequence = ImageSequence::<Rgb>::from_read_inferred(Trickle(&bytes))?;
    assert_eq!(sequence.count(), 1);
    Ok(())
}

#[test]
fn test_hex_codes_reject_multi_byte_characters() {
    for hex in ["€", "€€", "#€€", "é00", "é0", "€€ab"] {
        assert!(matches!(Rgb::from_hex(hex), Err(Error::InvalidHexCode(_))));
        assert!(matches!(Rgba::from_hex(hex), Err(Error::InvalidHexCode(_))));
    }
}

#[test]
fn test_luma_blending() {
    let (black, white) = (Luma::new(0), Luma::new(255));

    assert_eq!(black.merge_with_alpha(white, 128), Luma::new(128));
    assert_eq!(black.merge_with_alpha(white, 0), black);
    assert_eq!(black.merge_with_alpha(white, 255), white);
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

#[test]
fn test_invert_keeps_alpha() {
    let (color, inverted) = (Rgba::new(10, 20, 30, 40), Rgba::new(245, 235, 225, 40));

    assert_eq!(!color, inverted);
    assert_eq!(!Dynamic::Rgba(color), Dynamic::Rgba(inverted));
    assert_eq!((!Image::new(2, 2, color)).data(), [inverted; 4]);

    let paletted = Image::<Paletted8<Rgba>>::from_paletted_pixels(1, vec![color], [0]);
    assert_eq!((!paletted).color_at(0, 0), inverted);
}

#[test]
fn test_rgba_blending_is_rounded() {
    let exact = |base: Rgba, overlay: Rgba| {
        let [ba, oa] = [base.a, overlay.a].map(|a| f64::from(a) / 255.0);
        let a = oa + ba * (1.0 - oa);
        let blend = |b: u8, o: u8| (f64::from(b) * ba * (1.0 - oa) + f64::from(o) * oa) / a;
        [
            blend(base.r, overlay.r),
            blend(base.g, overlay.g),
            blend(base.b, overlay.b),
            a * 255.0,
        ]
    };

    for base_a in [0, 1, 77, 128, 254, 255] {
        for overlay_a in [1, 60, 128, 200, 254, 255] {
            for value in (0..=255).step_by(5) {
                let base = Rgba::new(value, 255, 3, base_a);
                let overlay = Rgba::new(255 - value, 255, 250, overlay_a);
                let Rgba { r, g, b, a } = base.merge(overlay);

                for (actual, exact) in [r, g, b, a].into_iter().zip(exact(base, overlay)) {
                    assert!(
                        (f64::from(actual) - exact).abs() < 0.51,
                        "{base:?} {overlay:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn test_paste_is_cut_off_at_the_edges() {
    let source = Image::from_fn(4, 4, |x, y| Luma::new((y * 4 + x + 1) as u8));
    let mut image = Image::new(5, 5, Luma::new(0));

    image.paste(3, 2, &source);
    assert_eq!(image.pixel(3, 2), &Luma::new(1));
    assert_eq!(image.pixel(4, 4), &Luma::new(10));
    assert_eq!(image.data().iter().filter(|p| p.value() > 0).count(), 6);

    let before = image.clone();
    image.paste(5, 0, &source);
    image.paste(0, u32::MAX, &source);
    assert_eq!(image.data(), before.data());
}

#[test]
fn test_paste_with_mask() {
    let source = Image::new(3, 2, Luma::new(9));
    let mask = Image::from_fn(3, 2, |x, y| BitPixel::new((x + y) % 2 == 0));
    let mut image = Image::new(4, 3, Luma::new(0));

    image.paste_with_mask(1, 1, &source, &mask);
    assert_eq!(
        image.data(),
        [0, 0, 0, 0, 0, 9, 0, 9, 0, 0, 9, 0].map(Luma::new)
    );
}

#[test]
fn test_rotate_flip_and_crop() {
    // Larger than, and not a multiple of, the block size used for rotations
    let (width, height) = (70, 45);
    let image = Image::from_fn(width, height, |x, y| Rgb::new(x as u8, y as u8, 1));
    let check = |actual: Image<Rgb>, dimensions, source: &dyn Fn(u32, u32) -> (u32, u32)| {
        let (w, h) = dimensions;
        let expected = Image::from_fn(w, h, |x, y| {
            let (x, y) = source(x, y);
            *image.pixel(x, y)
        });
        assert_eq!(actual.dimensions(), dimensions);
        assert_eq!(actual.data(), expected.data());
    };

    let size = image.dimensions();
    check(image.clone().rotated(90), (height, width), &|x, y| {
        (y, height - 1 - x)
    });
    check(image.clone().rotated(180), size, &|x, y| {
        (width - 1 - x, height - 1 - y)
    });
    check(image.clone().rotated(270), (height, width), &|x, y| {
        (width - 1 - y, x)
    });
    check(image.clone().flipped(), size, &|x, y| (x, height - 1 - y));
    check(image.clone().mirrored(), size, &|x, y| (width - 1 - x, y));
    check(image.clone().cropped(3, 5, 60, 41), (57, 36), &|x, y| {
        (x + 3, y + 5)
    });
}

#[test]
fn test_shapes_are_cut_off_at_the_top_left() {
    fn check<D: Draw<Luma>>(shape: impl Fn(u32, u32) -> D) {
        // Draw the shape such that it fits entirely, and compare that to it being cut off
        let blank = |size| Image::new(size, size, Luma::new(0));
        let expected = blank(24).with(&shape(12, 12)).cropped(11, 11, 24, 24);
        assert!(expected.data().contains(&Luma::new(255)));
        assert_eq!(blank(13).with(&shape(1, 1)).data(), expected.data());
    }

    let color = Luma::new(255);
    check(|x, y| Ellipse::circle(x, y, 5).with_fill(color));
    check(|x, y| {
        Ellipse::new()
            .with_position(x, y)
            .with_radii(6, 4)
            .with_fill(color)
    });
    check(|x, y| Line::new((x, y), (x + 5, y), color).with_thickness(6));
    check(|x, y| Line::new((x, y), (x, y + 5), color).with_thickness(6));
}

#[test]
fn test_translucent_shapes_are_blended_once() {
    let (base, color) = (Rgba::new(200, 100, 0, 255), Rgba::new(0, 50, 255, 99));
    let blended = base.merge(color);
    let image = || Image::new(80, 80, base).with_overlay_mode(OverlayMode::Merge);

    for shape in [
        Ellipse::circle(40, 40, 30),
        Ellipse::circle(5, 70, 30),
        Ellipse::new().with_position(40, 40).with_radii(35, 20),
        Ellipse::new().with_position(70, 10).with_radii(12, 30),
    ] {
        let image = image().with(&shape.with_fill(color));
        assert!(image.data().contains(&blended));
        assert!(image.data().iter().all(|p| *p == base || *p == blended));
    }
}

#[test]
fn test_rectangle_border_past_the_edges() {
    let (black, white) = (Rgb::black(), Rgb::white());
    let border = Border::new(white, 2).with_position(BorderPosition::Outset);
    let image = Image::new(10, 10, black).with(
        &Rectangle::at(1, 1)
            .with_size(5, 5)
            .with_fill(black)
            .with_border(border),
    );

    let is_border = |x, y| x < 8 && y < 8 && !((1..6).contains(&x) && (1..6).contains(&y));
    for (x, y) in (0..10).flat_map(|y| (0..10).map(move |x| (x, y))) {
        let expected = if is_border(x, y) { white } else { black };
        assert_eq!(image.pixel(x, y), &expected, "at ({x}, {y})");
    }
}

#[test]
fn test_overlaying_rows_matches_single_pixels() {
    // Longer than the blocks that are merged at once, where some of them are entirely opaque
    let base = Image::from_fn(150, 2, |x, y| {
        let alpha = if x < 70 && y == 0 {
            255
        } else {
            (x * 3 + y) as u8
        };
        Rgba::new((x * 7) as u8, (x * 5) as u8, x as u8, alpha)
    });
    let other = Image::from_fn(150, 2, |x, y| {
        Rgba::new(x as u8, (y * 99) as u8, (x * 11) as u8, (x * 13) as u8)
    });

    for mode in [OverlayMode::Replace, OverlayMode::Merge] {
        let pasted = base
            .clone()
            .with_overlay_mode(mode)
            .with(&Paste::new(&other));
        let color = Rgba::new(9, 200, 77, 150);
        let filled = base.clone().with_overlay_mode(mode);
        let filled = filled.with(&Rectangle::at(0, 0).with_size(150, 2).with_fill(color));

        for (x, y) in (0..2).flat_map(|y| (0..150).map(move |x| (x, y))) {
            let pixel = *base.pixel(x, y);
            assert_eq!(*pasted.pixel(x, y), pixel.overlay(*other.pixel(x, y), mode));
            assert_eq!(*filled.pixel(x, y), pixel.overlay(color, mode));
        }
    }
}

#[test]
fn test_luminance() {
    assert_eq!(Rgb::white().luminance(), 255);
    assert_eq!(Rgb::black().luminance(), 0);
    assert_eq!(Rgb::new(255, 0, 0).luminance(), 76);
    assert_eq!(Rgb::new(10, 200, 30).luminance(), 123);
}
