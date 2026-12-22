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
