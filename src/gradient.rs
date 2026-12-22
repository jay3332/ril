//! Handles rendering and logic of gradients.

#![allow(clippy::cast_lossless, clippy::cast_precision_loss)]

use crate::fill::{plot_each, BoundingBox, Fill, IntoFill};
use crate::{ImageViewMut, OverlayMode, Pixel, Rgba};

pub use colorgrad::{BlendMode, Interpolation};
use std::{array, ops::Range, sync::OnceLock};

/// Checks if the gradient is safe to call [`normalize_positions`].
fn check_positions<P: Pixel>(colors: &[(P, f64)]) {
    assert!(!colors.is_empty(), "gradient must have at least one color");

    let mut last_known = 0.0;
    for (_, pos) in colors {
        if pos.is_nan() {
            continue;
        }

        assert!(
            *pos >= last_known,
            "position {pos} is less than the last known position {last_known}",
        );
        last_known = *pos;
    }
}

/// # Safety
/// The preconditions below must be met:
/// * Known colors of `colors` must be sorted by position.
/// * `colors` must not be empty.
unsafe fn normalize_positions<P: Pixel>(colors: &mut [(P, f64)]) {
    // If the first position is nan, it will be normalized to 0.0.
    if colors.get_unchecked(0).1.is_nan() {
        colors[0].1 = 0.0;
    }

    // If the last position is nan, it will be normalized to 1.0.
    if colors.last().unwrap_unchecked().1.is_nan() {
        colors.last_mut().unwrap_unchecked().1 = 1.0;
    }

    let mut i = 0;
    loop {
        if i == colors.len() - 1 {
            break;
        }

        let position = colors.get_unchecked(i).1;
        let peek = colors.get_unchecked(i + 1).1;
        if !peek.is_nan() {
            i += 1;
            continue;
        }

        // Count the number of nan positions until the next known position.
        let start = i;
        let mut count = 1;
        let mut next_position;
        loop {
            next_position = colors.get_unchecked(start + count).1;
            if !next_position.is_nan() {
                break;
            }
            count += 1;
            i += 1;
        }

        let increment = (next_position - position) / count as f64;
        for j in 1..count {
            colors.get_unchecked_mut(start + j).1 = increment.mul_add(j as f64, position);
        }

        i += 1;
    }
}

fn into_colorgrad<P: Pixel>(
    mut colors: Vec<(P, f64)>,
    interpolation: Interpolation,
    blend_mode: BlendMode,
) -> (colorgrad::CustomGradient, Vec<f64>) {
    check_positions(&colors);
    // SAFETY: The preconditions are met.
    unsafe { normalize_positions(&mut colors) };
    // At least two positions are required to build a gradient
    if let [(color, _)] = colors[..] {
        colors = vec![(color, 0.0), (color, 1.0)];
    }

    let (colors, positions): (Vec<_>, Vec<_>) = colors
        .into_iter()
        .map(|(color, position)| {
            let Rgba { r, g, b, a } = color.as_rgba();
            (colorgrad::Color::from_rgba8(r, g, b, a), position)
        })
        .unzip();

    let mut gradient = colorgrad::CustomGradient::new();
    gradient
        .colors(&colors)
        .domain(&positions)
        .interpolation(interpolation)
        .mode(blend_mode);

    (gradient, positions)
}

/// Computes the colors of a gradient.
///
/// Computing a color is slow, so for larger areas the gradient is split into small bins. Whenever
/// both ends of a bin have the same color, that color can be used for everything in between. For all
/// other bins, and those where the gradient changes direction, the color is still computed so that
/// the result is the same. This is skipped if the gradient does not have to be exact, where every bin
/// has a single color.
#[derive(Debug)]
struct Colors<P: Pixel> {
    gradient: colorgrad::Gradient,
    // `colorgrad::Gradient` doesn't implement `Clone`, but it can be built again
    source: colorgrad::CustomGradient,
    positions: Vec<f64>,
    exact: bool,
    bin_count: usize,
    bins: OnceLock<Vec<Option<P>>>,
}

impl<P: Pixel> Colors<P> {
    fn new(
        colors: Vec<(P, f64)>,
        interpolation: Interpolation,
        blend_mode: BlendMode,
        exact: bool,
    ) -> Self {
        let (source, positions) = into_colorgrad(colors, interpolation, blend_mode);
        Self {
            gradient: source.build().expect("invalid gradient"),
            source,
            positions,
            exact,
            bin_count: 0,
            bins: OnceLock::new(),
        }
    }

    /// Prepares for filling the given area, which determines how many bins are worth creating.
    fn set_area(&mut self, (x1, y1, x2, y2): BoundingBox<u32>) {
        // Smaller bins are less likely to need their colors to be computed exactly
        let (min, max) = if self.exact {
            (512, 16384)
        } else {
            (256, 4096)
        };

        let bin_count = ((x2 - x1) as usize * (y2 - y1) as usize / 16).min(max);
        self.bin_count = if bin_count < min { 0 } else { bin_count };
        self.bins = OnceLock::new();
    }

    fn compute(&self, t: f64) -> P {
        let color = self.gradient.at(t).to_rgba8();
        P::from_raw_parts(crate::ColorType::Rgba, 8, &color).unwrap()
    }

    fn compute_bins(&self) -> Vec<Option<P>> {
        let (start, end) = self.gradient.domain();
        let size = (end - start) / self.bin_count as f64;
        if !self.exact {
            // The color in the middle of a bin is the closest one to all others
            return (0..self.bin_count)
                .map(|i| Some(self.compute(size.mul_add(i as f64 + 0.5, start))))
                .collect();
        }

        let mut last = self.compute(start);
        let mut bins = (1..=self.bin_count)
            .map(|i| {
                let next = self.compute(size.mul_add(i as f64, start));
                let previous = std::mem::replace(&mut last, next);
                (previous == next).then_some(next)
            })
            .collect::<Vec<_>>();

        // The first and last position are the ends of the gradient
        for position in self.positions.iter().skip(1).rev().skip(1) {
            let bin = self.bin(*position);
            // Rounding could place the position in the next or previous bin
            bins[bin.saturating_sub(1)..(bin + 2).min(self.bin_count)].fill(None);
        }
        bins
    }

    /// Returns the index of the bin for the given position. Anything before the start or after the
    /// end has the same color as the first or last bin.
    #[inline]
    fn bin(&self, t: f64) -> usize {
        let (start, end) = self.gradient.domain();
        let bin = (t - start) / (end - start) * self.bin_count as f64;
        (bin as usize).min(self.bin_count - 1)
    }

    #[inline]
    fn at(&self, t: f64) -> P {
        if self.bin_count == 0 {
            return self.compute(t);
        }

        let bins = self.bins.get_or_init(|| self.compute_bins());
        bins[self.bin(t)].unwrap_or_else(|| self.compute(t))
    }

    /// Whether [`Self::plot_nearest`] can be used.
    const fn is_nearest(&self) -> bool {
        !self.exact && self.bin_count > 0
    }

    /// Plots a row of pixels using the closest known colors. The function takes an x coordinate and
    /// returns the position in the gradient, which should be simple enough to be vectorized.
    #[allow(clippy::suboptimal_flops)] // `mul_add` is a function call if the target has no FMA
    fn plot_nearest(
        &self,
        image: &mut ImageViewMut<'_, P>,
        x: Range<u32>,
        y: u32,
        mode: OverlayMode,
        position: impl Fn(f32) -> f32,
    ) {
        const BLOCK: usize = 16;

        let bins = self.bins.get_or_init(|| self.compute_bins());
        let (start, end) = self.gradient.domain();
        let scale = (bins.len() as f64 / (end - start)) as f32;
        let (start, last) = (start as f32, (bins.len() - 1) as f32);

        let row = image.row_range_mut(x.clone(), y);
        for (pixels, x) in row.chunks_mut(BLOCK).zip(x.step_by(BLOCK)) {
            let positions: [f32; BLOCK] = array::from_fn(|i| {
                let bin = (position((x + i as u32) as f32) - start) * scale;
                bin.max(0.0).min(last)
            });
            let colors = positions.map(|bin| bins[bin as usize].unwrap_or_default());
            P::overlay_row(pixels, &colors[..pixels.len()], mode);
        }
    }
}

/// Approximates [`f32::atan2`] with an error of less than 0.0002 radians. Unlike the exact function,
/// this can be vectorized.
#[allow(clippy::suboptimal_flops)] // `mul_add` is a function call if the target has no FMA
fn approximate_atan2(y: f32, x: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};

    let (x_abs, y_abs) = (x.abs(), y.abs());
    let ratio = x_abs.min(y_abs) / x_abs.max(y_abs).max(f32::MIN_POSITIVE);
    let square = ratio * ratio;
    let angle =
        ((-0.046_496_475 * square + 0.159_314_22) * square - 0.327_622_76) * square * ratio + ratio;

    let angle = if y_abs > x_abs {
        FRAC_PI_2 - angle
    } else {
        angle
    };
    let angle = if x < 0.0 { PI - angle } else { angle };
    if y < 0.0 {
        -angle
    } else {
        angle
    }
}

impl<P: Pixel> Clone for Colors<P> {
    fn clone(&self) -> Self {
        Self {
            gradient: self.source.build().unwrap(),
            source: self.source.clone(),
            positions: self.positions.clone(),
            exact: self.exact,
            bin_count: self.bin_count,
            bins: self.bins.clone(),
        }
    }
}

/// A linear gradient.
///
/// # Example
/// ```
/// use ril::colors::{RED, BLUE};
///
/// # use ril::prelude::*;
/// # fn main() {
/// let mut image = Image::new(256, 256, Rgb::black());
/// let gradient = LinearGradient::new()
///     .with_angle_degrees(45.0)
///     .with_colors([RED, BLUE]);
///
/// image.draw(&Rectangle::from_bounding_box(64, 64, 192, 192).with_fill(gradient));
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct LinearGradient<P: Pixel> {
    /// The angle of the gradient in radians. Defaults to 0 radians. Angles outside the range
    /// `[0, 2 * PI)` will be normalized.
    pub angle: f64,
    /// A `Vec` of colors and their positions in the gradient, represented as `(color, position)`
    /// where `position` is a value in the range [0.0, 1.0].
    ///
    /// # Normalization of positions
    /// During building of this struct, there might be some positions that are `nan` which represent
    /// positions that will be normalized later. For example, `[0.0, nan, 1.0]` is normalized to
    /// `[0.0, 0.5, 1.0]` because `0.5` is the midpoint between `0.0` and `1.0`.
    ///
    /// Similarly, `[0.0, nan, nan, nan, 1.0]` is normalized to `[0.0, 0.25, 0.5, 0.75, 1.0]`
    /// because they evenly distribute between `0.0` and `1.0`.
    ///
    /// ## Normalization of endpoints
    /// If the first position is `nan`, it will be normalized to `0.0`. If the last position is
    /// `nan`, it will be normalized to `1.0`.
    pub colors: Vec<(P, f64)>,
    /// The interpolation mode to use when rendering the gradient. Defaults to
    /// [`Interpolation::Linear`].
    pub interpolation: Interpolation,
    /// The blending mode to use when rendering the gradient. Defaults to
    /// [`BlendMode::LinearRgb`]. If the gradient looks off or some colors are weirdly balanced,
    /// trying different blend modes here could help.
    pub blend_mode: BlendMode,
    /// Whether every pixel has exactly the color it should have, which is the default. See
    /// [`with_exact`][Self::with_exact] for more information.
    pub exact: bool,
}

impl<P: Pixel> Default for LinearGradient<P> {
    fn default() -> Self {
        Self {
            angle: 0.0,
            colors: Vec::new(),
            interpolation: Interpolation::Linear,
            blend_mode: BlendMode::LinearRgb,
            exact: true,
        }
    }
}

macro_rules! gradient_methods {
    () => {
        /// Sets the interpolation mode to use when rendering the gradient.
        #[must_use]
        pub const fn with_interpolation(mut self, interpolation: Interpolation) -> Self {
            self.interpolation = interpolation;
            self
        }

        /// Sets the blending mode to use when rendering the gradient.
        #[must_use]
        pub const fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
            self.blend_mode = blend_mode;
            self
        }

        /// Sets whether every pixel should have exactly the color it should have, which is the
        /// default.
        ///
        /// Disabling this makes larger gradients multiple times faster to draw, by reusing a limited
        /// amount of colors rather than computing the color of each pixel. The difference is usually
        /// not visible: channels tend to be off by 1 for large areas and by up to 5 for small ones,
        /// and hard edges between two colors can move by about a pixel.
        ///
        /// Small areas are always exact, since reusing colors would not be faster.
        ///
        /// # Example
        /// ```
        /// # use ril::prelude::*;
        /// let gradient = LinearGradient::new()
        ///     .with_colors([Rgb::new(255, 0, 0), Rgb::new(0, 0, 255)])
        ///     .with_exact(false);
        ///
        /// let image = Image::from_fill(1920, 1080, gradient);
        /// ```
        #[must_use]
        pub const fn with_exact(mut self, exact: bool) -> Self {
            self.exact = exact;
            self
        }

        /// Sets the start color of the gradient. This will be rendered at the position `0.0`.
        ///
        /// # Note
        /// This uses `insert` instead of `push` to ensure that the start color is always at the
        /// beginning of the gradient. This means other colors will be shifted to the right.
        #[must_use]
        pub fn with_start_color(mut self, color: P) -> Self {
            self.colors.insert(0, (color, 0.0));
            self
        }

        /// Sets the end color of the gradient. This will be rendered at the position `1.0`.
        #[must_use]
        pub fn with_end_color(mut self, color: P) -> Self {
            self.colors.push((color, 1.0));
            self
        }

        /// Adds a color to the gradient at the specified position in place.
        ///
        /// # Panics
        /// * If the position is outside of the range `[0.0, 1.0]`. For auto-normalized positions, see
        ///   [`Self::push_color`].
        pub fn push_color_at(&mut self, position: f64, color: P) {
            assert!(
                (0.0..=1.0).contains(&position),
                "position must be in the range [0.0, 1.0]"
            );
            self.colors.push((color, position));
        }

        /// Takes this gradient and adds a color to the gradient at the specified position.
        ///
        /// # Panics
        /// * If the position is outside of the range `[0.0, 1.0]`. For auto-normalized positions, see
        ///   [`Self::with_color`].
        #[must_use]
        pub fn with_color_at(mut self, position: f64, color: P) -> Self {
            self.push_color_at(position, color);
            self
        }

        /// Adds a color to the gradient, automatically calculating its position. See the documentation
        /// for [`Self::colors`] for more information of how colors are normalized.
        ///
        /// # See Also
        /// * [`Self::push_color_at`] for adding a color at a specific position.
        pub fn push_color(&mut self, color: P) {
            self.colors.push((color, f64::NAN));
        }

        /// Takes this gradient and adds a color to the gradient, automatically calculating its position.
        /// See the documentation for [`Self::colors`] for more information of how colors are normalized.
        ///
        /// # See Also
        /// * [`Self::with_color_at`] for adding a color at a specific position.
        #[must_use]
        pub fn with_color(mut self, color: P) -> Self {
            self.push_color(color);
            self
        }

        /// Extends the colors and positions of this gradient with those specified in the given
        /// iterator of tuples represented as `(color, position)`.
        ///
        /// # Panics
        /// * If any of the positions are outside of the range `[0.0, 1.0]`. For auto-normalized
        ///   positions, see [`Self::extend`].
        pub fn extend_with_positions<I: IntoIterator<Item = (P, f64)>>(&mut self, iter: I) {
            self.colors.extend(iter);
        }

        /// Takes this gradient and extends it with the colors and positions specified in the
        /// given iterator of tuples represented as `(color, position)`.
        ///
        /// # Panics
        /// * If any of the positions are outside of the range `[0.0, 1.0]`. For auto-normalized
        ///   positions, see [`Self::with_colors`].
        #[must_use]
        pub fn with_colors_and_positions<I: IntoIterator<Item = (P, f64)>>(
            mut self,
            iter: I,
        ) -> Self {
            self.extend_with_positions(iter);
            self
        }

        /// Extends the colors of this gradient with those specified in the given iterator.
        /// The positions of the colors will be automatically calculated. See the documentation for
        /// [`Self::colors`] for more information of how colors are normalized.
        ///
        /// # See Also
        /// * [`Self::extend_with_positions`] for adding colors at specific positions.
        pub fn extend<I: IntoIterator<Item = P>>(&mut self, iter: I) {
            self.colors
                .extend(iter.into_iter().map(|color| (color, f64::NAN)));
        }

        /// Takes this gradient and extends it with the colors specified in the given iterator.
        #[must_use]
        pub fn with_colors<I: IntoIterator<Item = P>>(mut self, iter: I) -> Self {
            self.extend(iter);
            self
        }
    };
}

macro_rules! gradient_impls {
    ($t:ident) => {
        impl<P: Pixel> FromIterator<P> for $t<P> {
            fn from_iter<I: IntoIterator<Item = P>>(iter: I) -> Self {
                Self::new().with_colors(iter)
            }
        }

        impl<P: Pixel> FromIterator<(P, f64)> for $t<P> {
            fn from_iter<I: IntoIterator<Item = (P, f64)>>(iter: I) -> Self {
                Self::new().with_colors_and_positions(iter)
            }
        }
    };
}

impl<P: Pixel> LinearGradient<P> {
    /// Creates a new [`LinearGradient`] with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the angle of the gradient in **radians**. Angles outside of the range `[0.0, 2 * PI)`
    /// will be normalized.
    ///
    /// If your angle is in degrees, the [`f64::to_radians`] method can be used to convert into
    /// degrees, or the convenience method [`Self::with_angle_degrees`] can be used.
    #[must_use]
    pub const fn with_angle(mut self, angle: f64) -> Self {
        self.angle = angle;
        self
    }

    /// A shortcut method to set the angle of the gradient in **degrees**. Angles outside of the
    /// range `[0.0, 360.0)` will be normalized.
    ///
    /// See [`Self::with_angle`] for more information.
    #[must_use]
    pub fn with_angle_degrees(self, angle: f64) -> Self {
        self.with_angle(angle.to_radians())
    }

    gradient_methods!();
}

gradient_impls!(LinearGradient);

impl<P: Pixel> IntoFill for LinearGradient<P> {
    type Pixel = P;
    type Fill = LinearGradientFill<Self::Pixel>;

    fn into_fill(mut self) -> Self::Fill {
        self.angle = self.angle.rem_euclid(std::f64::consts::TAU);
        // The functions are not exact, so make sure that horizontal and vertical gradients are straight
        let snap = |value: f64| if value.abs() < 1e-12 { 0.0 } else { value };
        let (ty, tx) = self.angle.sin_cos();
        let (ty, tx) = (snap(ty), snap(tx));
        let colors = Colors::new(self.colors, self.interpolation, self.blend_mode, self.exact);

        LinearGradientFill {
            x: 0.0,
            y: 0.0,
            tx,
            ty,
            width: 0.0,
            height: 0.0,
            half_width: 0.0,
            half_height: 0.0,
            colors,
            row: OnceLock::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct LinearGradientFill<P: Pixel> {
    x: f64,
    y: f64,
    tx: f64,
    ty: f64,
    width: f64,
    height: f64,
    half_width: f64,
    half_height: f64,
    colors: Colors<P>,
    /// The pixels of a row, which are the same for all of them if the gradient is horizontal.
    row: OnceLock<Vec<P>>,
}

impl<P: Pixel> LinearGradientFill<P> {
    /// Returns the position in the gradient of a pixel.
    fn position(&self, x: u32, y: u32) -> f64 {
        // Make the coordinates relative to the center of the bounding box.
        let x = x as f64 - self.half_width - self.x;
        let y = y as f64 - self.half_height - self.y;

        // Calculate the dot product of the position vector and the angle vector.
        // A perfectly horizontal or vertical line has no extent along one axis, so that axis does
        // not contribute to the position.
        let scale = |value: f64, extent: f64| if extent > 0.0 { value / extent } else { 0.0 };
        0.5 + scale(x, self.width).mul_add(self.tx, scale(y, self.height) * self.ty)
    }

    /// Plots a row if all pixels in it, or in a column, have the same color. There are few enough of
    /// them to always use exact colors.
    fn plot_straight(
        &self,
        image: &mut ImageViewMut<'_, P>,
        x: Range<u32>,
        y: u32,
        mode: OverlayMode,
    ) -> bool {
        let color = |x, y| self.colors.compute(self.position(x, y));
        if self.tx == 0.0 {
            P::overlay_row_with(image.row_range_mut(x.clone(), y), color(x.start, y), mode);
            return true;
        }

        let start = self.x as u32;
        let end = start + self.width as u32;
        if self.ty != 0.0 || x.start < start || x.end > end {
            return false;
        }
        let row = self
            .row
            .get_or_init(|| (start..end).map(|x| color(x, y)).collect());
        let target = image.row_range_mut(x.clone(), y);
        let source = &row[(x.start - start) as usize..][..target.len()];
        P::overlay_row(target, source, mode);
        true
    }
}

impl<P: Pixel> Fill<P> for LinearGradientFill<P> {
    fn set_bounding_box(&mut self, bounding_box: BoundingBox<u32>) {
        let (x1, y1, x2, y2) = bounding_box;
        self.colors.set_area(bounding_box);

        let width = (x2 - x1) as f64;
        let height = (y2 - y1) as f64;

        self.x = x1 as f64;
        self.y = y1 as f64;
        self.width = width;
        self.height = height;
        self.half_width = width / 2.0;
        self.half_height = height / 2.0;
        self.row = OnceLock::new();
    }

    fn get_pixel(&self, x: u32, y: u32) -> P {
        self.colors.at(self.position(x, y))
    }

    #[allow(clippy::suboptimal_flops)] // `mul_add` is a function call if the target has no FMA
    fn plot_row(&self, image: &mut ImageViewMut<'_, P>, x: Range<u32>, y: u32, mode: OverlayMode) {
        if self.plot_straight(image, x.clone(), y, mode) {
            return;
        }
        if !self.colors.is_nearest() {
            plot_each(self, image, x, y, mode);
            return;
        }

        // The position only changes by a constant amount for each pixel
        let step = self.tx / self.width;
        let offset = 0.5 - step * (self.x + self.half_width)
            + self.ty * (y as f64 - self.half_height - self.y) / self.height;
        let (step, offset) = (step as f32, offset as f32);

        self.colors
            .plot_nearest(image, x, y, mode, |x| step * x + offset);
    }
}

/// Represents where the center of a radial or conic gradient is placed.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum GradientPosition {
    /// A pair of coordinates relative to the shape rendered, where `0.0` is the left-most/top-most
    /// coordinate of the bounding box and `1.0` is the right-most/bottom-most coordinate of the
    /// bounding box. For example `Relative(0.5, 0.5)` indicates the center.
    Relative(f64, f64),
    /// A pair of absolute coordinates with accordance to the canvas (and not the shape itself).
    Absolute(u32, u32),
}

impl GradientPosition {
    /// A shorthand for `Relative(0.5, 0.5)`.
    pub const CENTER: Self = Self::Relative(0.5, 0.5);
}

impl Default for GradientPosition {
    fn default() -> Self {
        Self::CENTER
    }
}

/// How a radial gradient should cover its shape if the aspect ratio of the bounding box != 1.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum RadialGradientCover {
    /// Stretch the gradient. This is the default behavior.
    #[default]
    Stretch,
    /// Set the color stop at `1.0` to render at the end of the shortest side, in a way that shows
    /// the entire gradient.
    Shortest,
    /// Set the color stop at `1.0` to render at the end of the longest side, in a way that cuts
    /// off the gradient.
    Longest,
}

/// A radial gradient.
#[derive(Clone, Debug)]
pub struct RadialGradient<P: Pixel> {
    /// The position of the center of the radial gradient (where the radial gradient "radiates"
    /// from).
    pub position: GradientPosition,
    /// How the gradient should cover the bounding box.
    pub cover: RadialGradientCover,
    /// A `Vec` of colors and their positions in the gradient, represented as `(color, position)`
    /// where `position` is a value in the range [0.0, 1.0].
    ///
    /// # Normalization of positions
    /// During building of this struct, there might be some positions that are `nan` which represent
    /// positions that will be normalized later. For example, `[0.0, nan, 1.0]` is normalized to
    /// `[0.0, 0.5, 1.0]` because `0.5` is the midpoint between `0.0` and `1.0`.
    ///
    /// Similarly, `[0.0, nan, nan, nan, 1.0]` is normalized to `[0.0, 0.25, 0.5, 0.75, 1.0]`
    /// because they evenly distribute between `0.0` and `1.0`.
    ///
    /// ## Normalization of endpoints
    /// If the first position is `nan`, it will be normalized to `0.0`. If the last position is
    /// `nan`, it will be normalized to `1.0`.
    pub colors: Vec<(P, f64)>,
    /// The interpolation mode to use when rendering the gradient. Defaults to
    /// [`Interpolation::Linear`].
    pub interpolation: Interpolation,
    /// The blending mode to use when rendering the gradient. Defaults to
    /// [`BlendMode::LinearRgb`]. If the gradient looks off or some colors are weirdly balanced,
    /// trying different blend modes here could help.
    pub blend_mode: BlendMode,
    /// Whether every pixel has exactly the color it should have, which is the default. See
    /// [`with_exact`][Self::with_exact] for more information.
    pub exact: bool,
}

impl<P: Pixel> Default for RadialGradient<P> {
    fn default() -> Self {
        Self {
            position: GradientPosition::CENTER,
            cover: RadialGradientCover::Stretch,
            colors: Vec::new(),
            interpolation: Interpolation::Linear,
            blend_mode: BlendMode::LinearRgb,
            exact: true,
        }
    }
}

impl<P: Pixel> RadialGradient<P> {
    /// Creates a new empty radial gradient.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the position of the center of the radial gradient (where the radial gradient "radiates"
    /// from).
    #[must_use]
    pub const fn with_position(mut self, position: GradientPosition) -> Self {
        self.position = position;
        self
    }

    /// Sets how the gradient should cover the bounding box.
    #[must_use]
    pub const fn with_cover(mut self, cover: RadialGradientCover) -> Self {
        self.cover = cover;
        self
    }

    gradient_methods!();
}

gradient_impls!(RadialGradient);

impl<P: Pixel> IntoFill for RadialGradient<P> {
    type Pixel = P;
    type Fill = RadialGradientFill<Self::Pixel>;

    fn into_fill(self) -> Self::Fill {
        let colors = Colors::new(self.colors, self.interpolation, self.blend_mode, self.exact);
        let (cx, cy) = match self.position {
            GradientPosition::Absolute(x, y) => (x as f64, y as f64),
            GradientPosition::Relative(..) => (0.0, 0.0),
        };

        RadialGradientFill {
            cx,
            cy,
            dist: 0.0,
            ratio: 0.0,
            position: self.position,
            cover: self.cover,
            colors,
        }
    }
}

#[derive(Clone)]
pub struct RadialGradientFill<P: Pixel> {
    cx: f64,
    cy: f64,
    dist: f64,
    ratio: f64,
    position: GradientPosition,
    cover: RadialGradientCover,
    colors: Colors<P>,
}

impl<P: Pixel> Fill<P> for RadialGradientFill<P> {
    fn set_bounding_box(&mut self, bounding_box: BoundingBox<u32>) {
        let (x1, y1, x2, y2) = bounding_box;
        self.colors.set_area(bounding_box);

        let width = (x2 - x1) as f64;
        let height = (y2 - y1) as f64;

        self.dist = match self.cover {
            RadialGradientCover::Stretch | RadialGradientCover::Shortest => {
                if matches!(self.cover, RadialGradientCover::Stretch) {
                    self.ratio = height / width;
                }
                if width < height {
                    width
                } else {
                    height
                }
            }
            RadialGradientCover::Longest => {
                if width > height {
                    width
                } else {
                    height
                }
            }
        };

        if let GradientPosition::Relative(x, y) = self.position {
            self.cx = x.mul_add(width, x1 as f64);
            self.cy = y.mul_add(height, y1 as f64);
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> P {
        let dx = x as f64 - self.cx;
        let dy = y as f64 - self.cy;

        let dist = match self.cover {
            RadialGradientCover::Stretch => {
                if self.ratio < 1.0 {
                    dy.hypot(dx * self.ratio)
                } else {
                    dx.hypot(dy / self.ratio)
                }
            }
            _ => dx.hypot(dy),
        };

        // Get the color from the gradient
        self.colors.at(dist / self.dist)
    }

    #[allow(clippy::suboptimal_flops)] // `mul_add` is a function call if the target has no FMA
    fn plot_row(&self, image: &mut ImageViewMut<'_, P>, x: Range<u32>, y: u32, mode: OverlayMode) {
        if !self.colors.is_nearest() {
            plot_each(self, image, x, y, mode);
            return;
        }

        // Stretched gradients are scaled down along the longer axis
        let (scale_x, scale_y) = match self.cover {
            RadialGradientCover::Stretch if self.ratio < 1.0 => (self.ratio, 1.0),
            RadialGradientCover::Stretch => (1.0, self.ratio.recip()),
            _ => (1.0, 1.0),
        };
        let dy = (y as f64 - self.cy) * scale_y / self.dist;
        let (cx, scale_x, dy2) = (
            self.cx as f32,
            (scale_x / self.dist) as f32,
            (dy * dy) as f32,
        );

        self.colors.plot_nearest(image, x, y, mode, |x| {
            let dx = (x - cx) * scale_x;
            (dx * dx + dy2).sqrt()
        });
    }
}

/// A conic gradient.
#[derive(Clone, Debug)]
pub struct ConicGradient<P: Pixel> {
    /// The angle of the conic gradient, in radians. Defaults to `0.0`, where the start and end
    /// values will meet vertically at the top.
    pub angle: f64,
    /// The position of the center of the conic gradient. Defaults to the center of the bounding
    /// box.
    pub position: GradientPosition,
    /// A `Vec` of colors and their positions in the gradient, represented as `(color, position)`
    /// where `position` is a value in the range [0.0, 1.0].
    ///
    /// # Normalization of positions
    /// During building of this struct, there might be some positions that are `nan` which represent
    /// positions that will be normalized later. For example, `[0.0, nan, 1.0]` is normalized to
    /// `[0.0, 0.5, 1.0]` because `0.5` is the midpoint between `0.0` and `1.0`.
    ///
    /// Similarly, `[0.0, nan, nan, nan, 1.0]` is normalized to `[0.0, 0.25, 0.5, 0.75, 1.0]`
    /// because they evenly distribute between `0.0` and `1.0`.
    ///
    /// ## Normalization of endpoints
    /// If the first position is `nan`, it will be normalized to `0.0`. If the last position is
    /// `nan`, it will be normalized to `1.0`.
    pub colors: Vec<(P, f64)>,
    /// The interpolation mode to use when rendering the gradient. Defaults to
    /// [`Interpolation::Linear`].
    pub interpolation: Interpolation,
    /// The blending mode to use when rendering the gradient. Defaults to
    /// [`BlendMode::LinearRgb`]. If the gradient looks off or some colors are weirdly balanced,
    /// trying different blend modes here could help.
    pub blend_mode: BlendMode,
    /// Whether every pixel has exactly the color it should have, which is the default. See
    /// [`with_exact`][Self::with_exact] for more information.
    pub exact: bool,
}

impl<P: Pixel> Default for ConicGradient<P> {
    fn default() -> Self {
        Self {
            angle: 0.0,
            position: GradientPosition::CENTER,
            colors: Vec::new(),
            interpolation: Interpolation::Linear,
            blend_mode: BlendMode::LinearRgb,
            exact: true,
        }
    }
}

impl<P: Pixel> ConicGradient<P> {
    /// Creates a new conic gradient.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the angle of the gradient in **radians**. Angles outside of the range `[0.0, 2 * PI)`
    /// will be normalized.
    ///
    /// If your angle is in degrees, the [`f64::to_radians`] method can be used to convert into
    /// degrees, or the convenience method [`Self::with_angle_degrees`] can be used.
    #[must_use]
    pub const fn with_angle(mut self, angle: f64) -> Self {
        self.angle = angle;
        self
    }

    /// A shortcut method to set the angle of the gradient in **degrees**. Angles outside of the
    /// range `[0.0, 360.0)` will be normalized.
    ///
    /// See [`Self::with_angle`] for more information.
    #[must_use]
    pub fn with_angle_degrees(self, angle: f64) -> Self {
        self.with_angle(angle.to_radians())
    }

    /// Sets the position of the center of the gradient.
    #[must_use]
    pub const fn with_position(mut self, position: GradientPosition) -> Self {
        self.position = position;
        self
    }

    gradient_methods!();
}

gradient_impls!(ConicGradient);

impl<P: Pixel> IntoFill for ConicGradient<P> {
    type Pixel = P;
    type Fill = ConicGradientFill<Self::Pixel>;

    fn into_fill(self) -> Self::Fill {
        let colors = Colors::new(self.colors, self.interpolation, self.blend_mode, self.exact);
        let (cx, cy) = match self.position {
            GradientPosition::Absolute(x, y) => (x as f64, y as f64),
            GradientPosition::Relative(..) => (0.0, 0.0),
        };

        ConicGradientFill {
            cx,
            cy,
            angle: self.angle,
            position: self.position,
            colors,
        }
    }
}

/// A conic gradient fill.
#[derive(Clone, Debug)]
pub struct ConicGradientFill<P: Pixel> {
    cx: f64,
    cy: f64,
    angle: f64,
    position: GradientPosition,
    colors: Colors<P>,
}

impl<P: Pixel> Fill<P> for ConicGradientFill<P> {
    fn set_bounding_box(&mut self, bounding_box: BoundingBox<u32>) {
        let (x1, y1, x2, y2) = bounding_box;
        self.colors.set_area(bounding_box);

        if let GradientPosition::Relative(x, y) = self.position {
            let x1 = x1 as f64;
            let y1 = y1 as f64;

            self.cx = x.mul_add(x2 as f64 - x1, x1);
            self.cy = y.mul_add(y2 as f64 - y1, y1);
        }
    }

    fn get_pixel(&self, x: u32, y: u32) -> P {
        let mut angle = (x as f64 - self.cx).atan2(y as f64 - self.cy) - self.angle;
        angle /= std::f64::consts::TAU;

        // Get the color from the gradient
        self.colors.at(angle + 0.5)
    }

    #[allow(clippy::suboptimal_flops)] // `mul_add` is a function call if the target has no FMA
    fn plot_row(&self, image: &mut ImageViewMut<'_, P>, x: Range<u32>, y: u32, mode: OverlayMode) {
        if !self.colors.is_nearest() {
            plot_each(self, image, x, y, mode);
            return;
        }

        let (cx, dy) = (self.cx as f32, (y as f64 - self.cy) as f32);
        let offset = 0.5 - (self.angle / std::f64::consts::TAU) as f32;

        self.colors.plot_nearest(image, x, y, mode, |x| {
            approximate_atan2(x - cx, dy) / std::f32::consts::TAU + offset
        });
    }
}
