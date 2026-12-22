use ril::encodings::gif::GifEncoder;
use ril::filter::{Identity, Kernel, Mask};
use ril::pixel::Channels;
use ril::prelude::*;

#[test]
fn test_filter() -> ril::Result<()> {
    let mut image = Image::<Rgb>::open("tests/puffins.jpg")?;

    let metadata = EncoderMetadata::from(&image)
        .with_frame_count(20)
        .with_loop_count(LoopCount::Exactly(1));

    image.apply_filter(&Convolution::new(StaticKernel::<9, 9>::box_blur()));

    let mut encoder = GifEncoder::new(
        std::fs::File::create("tests/out/convolution_output.gif")?,
        metadata,
    )?;
    for i in 0..20 {
        let frame = Frame::from_image(image.clone().brightened(i * 5))
            .with_delay(std::time::Duration::from_millis(100));

        encoder.add_frame(&frame)?;
    }
    encoder.finish()?;

    image.save_inferred("tests/out/convolution_output.png")?;
    Ok(())
}

/// Creates an image with a pattern that has no symmetry.
fn sample<P: Pixel>(width: u32, height: u32, pixel: impl Fn(u8, u8, u8, u8) -> P) -> Image<P> {
    Image::from_fn(width, height, |x, y| {
        pixel(
            (x * 37 + y * 11) as u8,
            (x * y * 5) as u8,
            ((x ^ y) * 9) as u8,
            (x * 3 + y * 50) as u8,
        )
    })
}

/// Convolves the image in the most simple way possible.
fn convolve_reference(image: &Image<Rgb>, kernel: &impl Kernel) -> Image<Rgb> {
    let clamp = |i: usize, center: usize, max: u32| (i.saturating_sub(center) as u32).min(max - 1);
    Image::from_fn(image.width(), image.height(), |x, y| {
        let mut sums = [0.0; 3];
        for row in 0..kernel.height() {
            for column in 0..kernel.width() {
                let x = clamp(x as usize + column, kernel.width() / 2, image.width());
                let y = clamp(y as usize + row, kernel.height() / 2, image.height());
                let Rgb { r, g, b } = *image.pixel(x, y);
                for (sum, value) in sums.iter_mut().zip([r, g, b]) {
                    *sum += f64::from(value) * f64::from(kernel.weight(row, column));
                }
            }
        }
        let [r, g, b] = sums.map(|sum| (sum + 0.5) as u8);
        Rgb::new(r, g, b)
    })
}

const SIZES: [(u32, u32); 5] = [(1, 1), (2, 9), (9, 2), (1, 30), (23, 17)];

/// Makes sure that filtering pixels one by one is the same as filtering the entire image.
fn check_pixels<P: Pixel>(filter: &impl Filter<P, Output = P>, image: &Image<P>) {
    let expected = Image::from_fn(image.width(), image.height(), |x, y| {
        filter.apply_pixel(image.as_view(), x, y)
    });
    assert!(image.filtered(filter).data() == expected.data());
}

#[test]
fn test_convolution_matches_reference() {
    fn check(kernel: impl Kernel) {
        for (width, height) in SIZES {
            let image = sample(width, height, |r, g, b, _| Rgb::new(r, g, b));
            let expected = convolve_reference(&image, &kernel);
            let convolution = Convolution::new(&kernel);
            // Values could be rounded differently if they are exactly halfway
            for (actual, expected) in image
                .filtered(&convolution)
                .data()
                .iter()
                .zip(expected.data())
            {
                assert!(actual.r.abs_diff(expected.r) <= 1);
                assert!(actual.g.abs_diff(expected.g) <= 1);
                assert!(actual.b.abs_diff(expected.b) <= 1);
            }
            check_pixels(&convolution, &image);
        }
    }

    check(StaticKernel::<1, 1>::identity());
    check(StaticKernel::<5, 3>::box_blur());
    check(StaticKernel::<7, 7>::gaussian(1.5));
    check(StaticKernel::SOBEL_X);
    check(StaticKernel::EMBOSS);
    let weights = (0..20).map(|i| i as f32 / 40.0 - 0.2).collect::<Vec<_>>();
    check(DynamicKernel::new(weights, 4));
}

#[test]
fn test_kernels_can_be_evaluated_at_compile_time() {
    const GAUSSIAN: StaticKernel<5, 5> = StaticKernel::gaussian(1.0);
    const FILTER: Convolution<StaticKernel<3, 3>> = Convolution::new(
        StaticKernel::identity()
            .plus(StaticKernel::box_blur().scaled(2.0))
            .normalized(),
    )
    .with_bias(3.0);
    // This would not compile if it was not evaluated at compile time
    const _: () = assert!(GAUSSIAN.sum() > 0.999 && GAUSSIAN.sum() < 1.001);

    for (row, weights) in GAUSSIAN.weights().iter().enumerate() {
        for (column, &weight) in weights.iter().enumerate() {
            let (x, y) = (row as f64 - 2.0, column as f64 - 2.0);
            let expected = (-(x * x + y * y) / 2.0).exp();
            let center = f64::from(GAUSSIAN.weights()[2][2]);
            assert!((f64::from(weight) / center - expected).abs() < 1e-6);
        }
    }

    let filtered = Image::new(3, 3, Luma::new(100)).filtered(&FILTER);
    assert!(filtered.data().iter().all(|&p| p == Luma::new(103)));
}

#[test]
fn test_convolution_preserves_flat_images() {
    fn check<P: Channels>(pixel: P) {
        let image = Image::new(9, 5, pixel);
        let is_same = |image: Image<P>| image.data().iter().all(|p| *p == pixel);

        assert!(is_same(image.filtered(&Convolution::new(StaticKernel::<
            3,
            3,
        >::box_blur(
        )))));
        assert!(is_same(image.filtered(&Convolution::sharpen(1.0))));
        let kernel = DynamicKernel::new(vec![1.0; 21], 7).normalized();
        assert!(is_same(image.filtered(&Convolution::new(kernel))));
    }

    check(Luma::new(255));
    check(Rgb::new(255, 100, 0));
    check(Rgba::new(255, 100, 1, 255));
    check(Rgba::new(255, 100, 1, 77));
}

#[test]
fn test_convolution_with_non_square_kernel() {
    let image = Image::from_fn(4, 3, |x, y| Luma::new((x * 10 + y) as u8));

    // One row and three columns, which takes on the value of the pixel to the left
    let shift = DynamicKernel::new([1.0, 0.0, 0.0], 3);
    assert_eq!((shift.width(), shift.height()), (3, 1));

    let shifted = image.filtered(&Convolution::new(shift));
    assert_eq!(shifted.pixel(2, 1), &Luma::new(11));
    assert_eq!(shifted.pixel(0, 2), &Luma::new(2), "edges are extended");
}

#[test]
fn test_convolution_with_alpha() {
    // Red and opaque on the left, green but invisible on the right
    let image = Image::from_fn(8, 1, |x, _| {
        if x < 4 {
            Rgba::new(200, 0, 0, 255)
        } else {
            Rgba::new(0, 200, 0, 0)
        }
    });
    let blur = Convolution::new(StaticKernel::<3, 1>::box_blur());

    let blurred = image.filtered(&blur);
    assert_eq!(blurred.pixel(3, 0), &Rgba::new(200, 0, 0, 170));
    assert_eq!(blurred.pixel(4, 0), &Rgba::new(200, 0, 0, 85));

    let blurred = image.filtered(&blur.with_preserved_alpha());
    assert_eq!(blurred.pixel(3, 0), &Rgba::new(133, 67, 0, 255));

    let edges = image.filtered(&Convolution::edges());
    assert!(edges
        .pixels()
        .flatten()
        .map(|p| p.a)
        .eq([255, 255, 255, 255, 0, 0, 0, 0]));
}

#[test]
fn test_filtering_views() {
    let image = sample(23, 17, |r, g, b, _| Rgb::new(r, g, b));
    let filter = Convolution::new(StaticKernel::<5, 5>::box_blur());
    let expected = image.clone().cropped(3, 2, 20, 11).filtered(&filter);

    assert_eq!(
        image.view(3, 2, 20, 11).filtered(&filter).data(),
        expected.data()
    );

    let mut filtered = image.clone();
    filtered.view_mut(3, 2, 20, 11).apply_filter(&filter);
    let expected = image.with(&Paste::new(&expected).with_position(3, 2));
    assert_eq!(filtered.data(), expected.data());
}

#[test]
fn test_mask_filter() {
    let image = sample(9, 7, |r, _, _, _| Luma::new(r));
    let mask = Image::from_fn(9, 7, |x, y| BitPixel::new(x > y));
    let blur = Convolution::new(StaticKernel::<3, 3>::box_blur());
    let blurred = image.filtered(&blur);

    let filter = Mask::new(&blur, &mask);
    let expected = Image::from_fn(9, 7, |x, y| {
        let source = if x > y { &blurred } else { &image };
        *source.pixel(x, y)
    });
    assert_eq!(image.filtered(&filter).data(), expected.data());
    check_pixels(&filter, &image);
    check_pixels(&Identity, &image);
}

/// Checks everything that has to be true for every filter that does not change flat images.
fn check_common(filter: &(impl Filter<Luma, Output = Luma> + Filter<Rgba, Output = Rgba>)) {
    for (width, height) in SIZES {
        check_pixels(filter, &sample(width, height, |r, _, _, _| Luma::new(r)));
        check_pixels(filter, &sample(width, height, Rgba::new));

        for alpha in [255, 77] {
            let image = Image::new(width, height, Rgba::new(255, 100, 1, alpha));
            assert!(image.filtered(filter).data() == image.data());
        }
    }
}

#[test]
fn test_filters_preserve_flat_images_and_match_single_pixels() {
    check_common(&BoxBlur::new(0));
    check_common(&BoxBlur::new(2));
    check_common(&BoxBlur::new(40));
    check_common(&GaussianBlur::new(0.0));
    check_common(&GaussianBlur::new(0.7));
    check_common(&GaussianBlur::new(12.0));
    check_common(&UnsharpMask::new(1.0, 1.5).with_threshold(4));
    check_common(&Median::new(0));
    check_common(&Median::new(1));
    check_common(&Median::new(3));
    check_common(&Median::new(40));
}

/// Makes sure that no channels differ by more than 1, which is only due to rounding.
fn assert_close(actual: &Image<Rgba>, expected: &Image<Rgba>) {
    for (actual, expected) in actual.data().iter().zip(expected.data()) {
        let (a, b) = (actual.as_rgba_tuple(), expected.as_rgba_tuple());
        let close = |a: u8, b: u8| a.abs_diff(b) <= 1;
        assert!(
            close(a.0, b.0) && close(a.1, b.1) && close(a.2, b.2) && close(a.3, b.3),
            "{a:?} {b:?}"
        );
    }
}

#[test]
fn test_blurs_match_convolutions() {
    for (width, height) in SIZES {
        // Colors are imprecise when there is almost no alpha, so do not test that here
        let image = sample(width, height, |r, g, b, a| Rgba::new(r, g, b, a | 128));

        let kernel = StaticKernel::<7, 7>::box_blur();
        let expected = image.filtered(&Convolution::new(kernel));
        assert_close(&image.filtered(&BoxBlur::new(3)), &expected);

        let kernel = StaticKernel::<11, 11>::gaussian(1.5);
        let expected = image.filtered(&Convolution::new(kernel));
        assert_close(&image.filtered(&GaussianBlur::new(1.5)), &expected);
    }
}

#[test]
fn test_box_blur_with_largest_radius() {
    let image = Image::new(3, 2, Rgba::white());
    let blurred = image.filtered(&BoxBlur::new(BoxBlur::MAX_RADIUS));
    assert_eq!(blurred.data(), image.data());
}

#[test]
fn test_median_matches_sorting() {
    for (width, height) in SIZES {
        let image = sample(width, height, |r, g, b, _| Rgb::new(r, g, b));
        for radius in [1, 2, 5] {
            let clamp = |i: u32, max: u32| i.saturating_sub(radius).min(max - 1);
            let expected = Image::from_fn(width, height, |x, y| {
                let size = radius * 2 + 1;
                let mut channels = [Vec::new(), Vec::new(), Vec::new()];
                for (i, j) in (0..size).flat_map(|i| (0..size).map(move |j| (i, j))) {
                    let Rgb { r, g, b } = *image.pixel(clamp(x + i, width), clamp(y + j, height));
                    channels[0].push(r);
                    channels[1].push(g);
                    channels[2].push(b);
                }
                let [r, g, b] = channels.map(|mut values| {
                    values.sort_unstable();
                    values[values.len() / 2]
                });
                Rgb::new(r, g, b)
            });
            assert!(image.filtered(&Median::new(radius)).data() == expected.data());
        }
    }
}

#[test]
fn test_median_ignores_color_of_transparent_pixels() {
    // Only one out of three pixels is visible
    let image = Image::from_fn(9, 9, |x, _| {
        if x % 3 == 0 {
            Rgba::new(200, 0, 0, 255)
        } else {
            Rgba::new(0, 200, 0, 0)
        }
    });
    let filtered = image.filtered(&Median::new(2));
    assert_eq!(filtered.pixel(4, 4), &Rgba::new(200, 0, 0, 0));
}

#[test]
fn test_sobel() {
    // There is a vertical edge in the middle
    let image = Image::from_fn(6, 4, |x, _| Rgba::new(if x < 3 { 0 } else { 20 }, 7, 0, 99));
    let edges = image.filtered(&Sobel);
    for (x, pixel) in edges.rows().flat_map(|row| row.iter().enumerate()) {
        let expected = if x == 2 || x == 3 { 80 } else { 0 };
        assert_eq!(pixel, &Rgba::new(expected, 0, 0, 99));
    }

    let image = sample(9, 7, |r, _, _, _| Luma::new(r));
    check_pixels(&Sobel, &image);
}

#[test]
fn test_unsharp_mask() {
    let image = Image::from_fn(8, 1, |x, _| Luma::new(if x < 4 { 100 } else { 110 }));

    let values = |image: Image<Luma>| image.data().iter().map(Luma::value).collect::<Vec<_>>();
    let sharpened = values(image.filtered(&UnsharpMask::new(1.0, 1.0)));
    // The difference along the edge is increased, but nothing changes further away from it
    assert!(sharpened[3] < 100 && sharpened[4] > 110);
    assert_eq!((sharpened[0], sharpened[7]), (100, 110));

    // The difference to the blurred image is less than the threshold
    let filter = UnsharpMask::new(1.0, 1.0).with_threshold(6);
    assert_eq!(values(image.filtered(&filter)), values(image));
}

#[test]
#[should_panic(expected = "sigma must be positive")]
fn test_invalid_sigma() {
    let _ = GaussianBlur::new(f32::NAN);
}
