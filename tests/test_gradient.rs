#![cfg(feature = "gradient")]

use ril::prelude::*;

#[test]
fn test_gradients_do_not_change_colors() {
    let color = Rgba::new(128, 64, 200, 77);

    let check = |image: Image<Rgba>| assert!(image.data().iter().all(|&pixel| pixel == color));
    let base = Image::new(9, 9, Rgba::transparent());

    for mode in [GradientBlendMode::Rgb, GradientBlendMode::LinearRgb] {
        let gradient = LinearGradient::new().with_colors([color, color]);
        let gradient = gradient.with_blend_mode(mode);
        check(
            base.clone()
                .with(&Rectangle::at(0, 0).with_size(9, 9).with_fill(gradient)),
        );

        let gradient = RadialGradient::new().with_colors([color, color]);
        let gradient = gradient.with_blend_mode(mode);
        check(
            base.clone()
                .with(&Rectangle::at(0, 0).with_size(9, 9).with_fill(gradient)),
        );

        let gradient = ConicGradient::new().with_colors([color, color]);
        let gradient = gradient.with_blend_mode(mode);
        check(
            base.clone()
                .with(&Rectangle::at(0, 0).with_size(9, 9).with_fill(gradient)),
        );
    }
}

#[test]
fn test_single_color_gradient() {
    let color = Rgba::new(1, 2, 3, 4);
    let mut image = Image::new(9, 9, Rgba::black());
    image.draw(
        &Rectangle::at(0, 0)
            .with_size(9, 9)
            .with_fill(LinearGradient::new().with_color(color)),
    );
    assert_eq!(image.data(), [color; 81]);
}
