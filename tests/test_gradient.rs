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

fn draw_gradient(size: (u32, u32), fill: impl IntoFill<Pixel = Rgba>) -> Image<Rgba> {
    let rectangle = Rectangle::at(3, 5).with_size(size.0, size.1);
    Image::new(size.0 + 8, size.1 + 8, Rgba::white()).with(&rectangle.with_fill(fill))
}

#[test]
fn test_gradient_colors_are_exact() {
    let colors = [
        Rgba::new(255, 0, 9, 255),
        Rgba::new(0, 200, 0, 20),
        Rgba::new(7, 0, 255, 130),
    ];
    // The gradient is horizontal, so the height only determines whether the area is large enough for
    // colors to be reused
    let gradient = LinearGradient::new().with_colors(colors);
    let fill = |height| {
        let fill = gradient.clone().into_fill();
        fill.with_bounding_box((0, 0, 3000, height))
    };
    let (small, large) = (fill(1), fill(400));
    for x in 0..3000 {
        assert_eq!(small.get_pixel(x, 0), large.get_pixel(x, 0));
    }
}

#[test]
fn test_inexact_gradients_are_close() {
    let colors = [
        Rgba::new(255, 0, 9, 255),
        Rgba::new(0, 200, 0, 20),
        Rgba::new(7, 0, 255, 130),
    ];

    macro_rules! assert_close {
        ($gradient:expr) => {{
            let gradient = $gradient.with_colors(colors);
            for size in [(700, 300), (90, 120), (12, 8)] {
                let exact = draw_gradient(size, gradient.clone());
                let inexact = draw_gradient(size, gradient.clone().with_exact(false));

                let differences = exact.data().iter().zip(inexact.data()).map(|(a, b)| {
                    let (a, b) = (a.as_bytes(), b.as_bytes());
                    (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap()
                });
                let difference = differences.max().unwrap();
                println!("{} {size:?}: {difference}", stringify!($gradient));
                assert!(difference <= 6, "colors differ by {difference}");
            }
        }};
    }

    assert_close!(LinearGradient::new());
    assert_close!(LinearGradient::new().with_angle(1.9));
    assert_close!(RadialGradient::new());
    assert_close!(RadialGradient::new().with_cover(RadialGradientCover::Longest));
    assert_close!(RadialGradient::new().with_position(GradientPosition::Absolute(50, 60)));
    assert_close!(ConicGradient::new().with_angle(0.9));
}
