use ril::prelude::*;

#[test]
fn test_jpeg() -> ril::Result<()> {
    let image = Image::<Rgb>::open("tests/sample.jpg")?;
    assert_eq!(image.dimensions(), (1024, 1024));

    image.save_inferred("tests/out/jpg_encode_output.jpg")
}

#[test]
fn test_jpeg_rejects_oversized_images() {
    let result = Image::new(70_000, 1, Rgb::black()).encode(ImageFormat::Jpeg, &mut Vec::new());

    assert!(matches!(result, Err(ril::Error::EncodingError(_))));
}
