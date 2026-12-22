use ril::encodings::gif::GifEncoder;
use ril::prelude::*;

#[test]
fn test_filter() -> ril::Result<()> {
    let mut image = Image::<Rgb>::open("tests/puffins.jpg")?;

    let metadata = EncoderMetadata::from(&image)
        .with_frame_count(20)
        .with_loop_count(LoopCount::Exactly(1));

    // let convolution = Convolution::<9, 9, _, _>::box_blur();
    let convolution = DynamicConvolution::new(vec![1.0 / 81.0; 81], 9);
    image.apply_filter(&convolution);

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

#[test]
fn test_convolution_preserves_flat_images() {
    let image = Image::new(9, 5, Luma::new(255));

    let blur: Convolution<3, 3, 1, Luma> = Convolution::box_blur();
    let blurred = image.clone().filtered(&blur);
    assert!(blurred.data().iter().all(|&p| p == Luma::new(255)));

    let blur = DynamicConvolution::<1, Luma>::new(vec![1.0 / 21.0; 21], 7);
    let blurred: Image<Luma> = image.filtered(&blur);
    assert!(blurred.data().iter().all(|&p| p == Luma::new(255)));
}

#[test]
fn test_dynamic_convolution_with_non_square_kernel() {
    let image = Image::from_fn(4, 3, |x, y| Luma::new((x * 10 + y) as u8));

    // One row and three columns, which takes on the value of the pixel to the left
    let shift = DynamicConvolution::<1, Luma>::new(vec![1.0, 0.0, 0.0], 3);
    assert_eq!(shift.dimensions(), (1, 3));

    let shifted: Image<Luma> = image.filtered(&shift);
    assert_eq!(shifted.pixel(2, 1), &Luma::new(11));
    assert_eq!(shifted.pixel(0, 2), &Luma::new(2), "edges are extended");
}

#[test]
fn test_convolving_images_matches_convolving_pixels() {
    fn check(filter: &impl ril::filter::Filter<Input = Rgb, Output = Rgb>, image: &Image<Rgb>) {
        let expected = Image::from_fn(image.width(), image.height(), |x, y| {
            filter.apply_pixel(image, x, y, *image.pixel(x, y))
        });
        assert_eq!(filter.apply_image(image).data(), expected.data());
    }

    // Includes images that are smaller than the kernel
    for (width, height) in [(1, 1), (2, 9), (9, 2), (23, 17)] {
        let image = Image::from_fn(width, height, |x, y| {
            Rgb::new((x * 37 + y * 11) as u8, (x * y * 5) as u8, (x ^ y) as u8)
        });

        check(&Convolution::<5, 3, 3, Rgb>::box_blur(), &image);
        let kernel = (0..20).map(|i| f64::from(i) / 40.0 - 0.2).collect();
        check(&DynamicConvolution::<3, Rgb>::new(kernel, 4), &image);
    }
}
