//! Matrices of weights that images can be convolved with.

#![allow(clippy::cast_precision_loss)] // kernels are nowhere near large enough for this to matter

/// A matrix of weights that an image can be convolved with, see
/// [`Convolution`][super::Convolution].
///
/// Use [`StaticKernel`] if you know the size of the kernel at compile time, and [`DynamicKernel`] if
/// you do not.
pub trait Kernel {
    /// Returns the width of the kernel, which is the amount of columns. This must not be zero.
    fn width(&self) -> usize;

    /// Returns the height of the kernel, which is the amount of rows. This must not be zero.
    fn height(&self) -> usize;

    /// Returns the weight at the given position in the matrix.
    ///
    /// # Panics
    /// * The position is outside of the matrix.
    fn weight(&self, row: usize, column: usize) -> f32;

    /// Returns the sum of all weights. If this is not `1`, then the filtered image has a different
    /// brightness than the original one.
    fn sum(&self) -> f32 {
        (0..self.height())
            .flat_map(|row| (0..self.width()).map(move |column| self.weight(row, column)))
            .sum()
    }
}

impl<K: Kernel + ?Sized> Kernel for &K {
    fn width(&self) -> usize {
        (**self).width()
    }

    fn height(&self) -> usize {
        (**self).height()
    }

    fn weight(&self, row: usize, column: usize) -> f32 {
        (**self).weight(row, column)
    }
}

/// Returns `e^-x` for a positive `x`. Functions such as [`f64::exp`] are not const.
#[allow(clippy::while_float)] // these always terminate, as `x` is halved and `i` is a whole number
const fn exp_negative(mut x: f64) -> f64 {
    // The result is smaller than what can be represented
    if x > 700.0 {
        return 0.0;
    }

    // e^-x = (e^(-x / 2))^2, use this to only have to approximate small values
    let mut halvings = 0;
    while x > 0.5 {
        x /= 2.0;
        halvings += 1;
    }

    let (mut result, mut term, mut i) = (1.0, 1.0, 1.0);
    while i < 16.0 {
        term *= -x / i;
        result += term;
        i += 1.0;
    }

    while halvings > 0 {
        result *= result;
        halvings -= 1;
    }
    result
}

/// Returns the weight of a one-dimensional Gaussian function, which is not normalized.
const fn gaussian_weight(index: usize, center: usize, sigma: f32) -> f64 {
    if index == center {
        return 1.0;
    }
    let distance = index.abs_diff(center) as f64 / sigma as f64;
    exp_negative(distance * distance / 2.0)
}

const fn assert_sigma(sigma: f32) {
    assert!(
        sigma >= 0.0 && sigma < f32::INFINITY,
        "sigma must be positive and finite"
    );
}

/// Returns the normalized weights of one axis of a Gaussian blur.
///
/// A Gaussian function never reaches zero, but almost all of it is within three standard deviations.
pub(super) fn gaussian_weights(sigma: f32) -> Vec<f32> {
    assert_sigma(sigma);

    let radius = (sigma * 3.0).ceil() as usize;
    let weights = (0..=radius * 2)
        .map(|i| gaussian_weight(i, radius, sigma))
        .collect::<Vec<_>>();
    let sum = weights.iter().sum::<f64>();
    weights.into_iter().map(|w| (w / sum) as f32).collect()
}

/// A kernel with a size that is known at compile time.
///
/// Everything about this can be evaluated at compile time, including blurs and normalization. This
/// makes it possible to store kernels, and [convolutions][super::Convolution] of them, in constants.
///
/// # Example
/// ```
/// # use ril::prelude::*;
/// const EDGES: StaticKernel<3, 3> = StaticKernel::new([
///     [ 0.0, -1.0,  0.0],
///     [-1.0,  4.0, -1.0],
///     [ 0.0, -1.0,  0.0],
/// ]);
/// // Adding the edges back to the image sharpens it
/// const SHARPEN: StaticKernel<3, 3> = StaticKernel::identity().plus(EDGES.scaled(0.5));
///
/// assert_eq!(SHARPEN.weights()[1], [-0.5, 3.0, -0.5]);
/// ```
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct StaticKernel<const WIDTH: usize, const HEIGHT: usize> {
    weights: [[f32; WIDTH]; HEIGHT],
}

// Iterators cannot be used in const functions
#[allow(clippy::needless_range_loop)]
impl<const WIDTH: usize, const HEIGHT: usize> StaticKernel<WIDTH, HEIGHT> {
    /// Creates a new kernel with the given weights, as an array of rows.
    ///
    /// This does not compile if the kernel is empty.
    #[must_use]
    pub const fn new(weights: [[f32; WIDTH]; HEIGHT]) -> Self {
        const { assert!(WIDTH > 0 && HEIGHT > 0, "kernels must not be empty") };
        Self { weights }
    }

    /// Creates a kernel where the weight at each position is the product of the weight of its column
    /// in `horizontal`, and the weight of its row in `vertical`.
    #[must_use]
    pub const fn from_axes(horizontal: [f32; WIDTH], vertical: [f32; HEIGHT]) -> Self {
        let mut weights = [[0.0; WIDTH]; HEIGHT];
        let mut row = 0;
        while row < HEIGHT {
            let mut column = 0;
            while column < WIDTH {
                weights[row][column] = horizontal[column] * vertical[row];
                column += 1;
            }
            row += 1;
        }
        Self::new(weights)
    }

    /// Creates a kernel which does not change the image.
    #[must_use]
    pub const fn identity() -> Self {
        let mut weights = [[0.0; WIDTH]; HEIGHT];
        weights[HEIGHT / 2][WIDTH / 2] = 1.0;
        Self::new(weights)
    }

    /// Creates a kernel which averages all pixels that it covers.
    ///
    /// Prefer [`BoxBlur`][super::BoxBlur] for anything but small sizes, as its performance does not
    /// depend on the size.
    #[must_use]
    pub const fn box_blur() -> Self {
        Self::new([[1.0 / (WIDTH * HEIGHT) as f32; WIDTH]; HEIGHT])
    }

    /// Creates a kernel for a Gaussian blur with the given standard deviation. This is always
    /// normalized, even if the kernel is too small to cover all of the blur.
    ///
    /// Prefer [`GaussianBlur`][super::GaussianBlur] for anything but small sizes, which is faster and
    /// picks the right size by itself.
    ///
    /// # Panics
    /// * `sigma` is negative or not finite.
    #[must_use]
    pub const fn gaussian(sigma: f32) -> Self {
        assert_sigma(sigma);

        let mut horizontal = [0.0; WIDTH];
        let mut vertical = [0.0; HEIGHT];
        let mut i = 0;
        while i < WIDTH {
            horizontal[i] = gaussian_weight(i, WIDTH / 2, sigma) as f32;
            i += 1;
        }
        i = 0;
        while i < HEIGHT {
            vertical[i] = gaussian_weight(i, HEIGHT / 2, sigma) as f32;
            i += 1;
        }
        Self::from_axes(horizontal, vertical).normalized()
    }

    /// Returns the weights of the kernel, as an array of rows.
    #[must_use]
    pub const fn weights(&self) -> &[[f32; WIDTH]; HEIGHT] {
        &self.weights
    }

    /// Returns the sum of all weights. If this is not `1`, then the filtered image has a different
    /// brightness than the original one.
    #[must_use]
    pub const fn sum(&self) -> f32 {
        let mut sum = 0.0;
        let mut row = 0;
        while row < HEIGHT {
            let mut column = 0;
            while column < WIDTH {
                sum += self.weights[row][column];
                column += 1;
            }
            row += 1;
        }
        sum
    }

    /// Returns this kernel with every weight multiplied by `factor`.
    #[must_use]
    pub const fn scaled(mut self, factor: f32) -> Self {
        let mut row = 0;
        while row < HEIGHT {
            let mut column = 0;
            while column < WIDTH {
                self.weights[row][column] *= factor;
                column += 1;
            }
            row += 1;
        }
        self
    }

    /// Returns the sum of this kernel and another one. Convolving an image with the result is the
    /// same as convolving it with each kernel and adding the results together.
    #[must_use]
    pub const fn plus(mut self, other: Self) -> Self {
        let mut row = 0;
        while row < HEIGHT {
            let mut column = 0;
            while column < WIDTH {
                self.weights[row][column] += other.weights[row][column];
                column += 1;
            }
            row += 1;
        }
        self
    }

    /// Returns this kernel scaled such that the sum of all weights is `1`, which preserves the
    /// brightness of images.
    ///
    /// The kernel is returned as is if its sum is `0`, since there is no way to scale it.
    #[must_use]
    pub const fn normalized(self) -> Self {
        let sum = self.sum();
        if sum == 0.0 {
            return self;
        }
        self.scaled(1.0 / sum)
    }
}

impl StaticKernel<3, 3> {
    /// The horizontal part of the Sobel operator, which finds vertical edges.
    pub const SOBEL_X: Self = Self::from_axes([-1.0, 0.0, 1.0], [1.0, 2.0, 1.0]);

    /// The vertical part of the Sobel operator, which finds horizontal edges.
    pub const SOBEL_Y: Self = Self::from_axes([1.0, 2.0, 1.0], [-1.0, 0.0, 1.0]);

    /// Finds edges in all directions, by comparing each pixel to all of its neighbors.
    pub const EDGES: Self = Self::new([[-1.0, -1.0, -1.0], [-1.0, 8.0, -1.0], [-1.0, -1.0, -1.0]]);

    /// Makes an image look like it is raised from its surface, with light from the bottom right.
    pub const EMBOSS: Self = Self::new([[-2.0, -1.0, 0.0], [-1.0, 1.0, 1.0], [0.0, 1.0, 2.0]]);

    /// Creates a kernel which sharpens an image. An amount of `0` does not change the image, and `1`
    /// is the usual amount.
    #[must_use]
    pub const fn sharpen(amount: f32) -> Self {
        let edges = Self::new([[0.0, -1.0, 0.0], [-1.0, 4.0, -1.0], [0.0, -1.0, 0.0]]);
        Self::identity().plus(edges.scaled(amount))
    }
}

impl<const WIDTH: usize, const HEIGHT: usize> Kernel for StaticKernel<WIDTH, HEIGHT> {
    fn width(&self) -> usize {
        WIDTH
    }

    fn height(&self) -> usize {
        HEIGHT
    }

    fn weight(&self, row: usize, column: usize) -> f32 {
        self.weights[row][column]
    }
}

/// A kernel with a size that is only known at runtime.
///
/// # Example
/// ```
/// # use ril::prelude::*;
/// # let radius = 2;
/// // Blurs horizontally by a radius which is not known at compile time
/// let kernel = DynamicKernel::new(vec![1.0; radius * 2 + 1], radius * 2 + 1).normalized();
/// let blur = Convolution::new(kernel);
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicKernel {
    weights: Vec<f32>,
    width: usize,
}

impl DynamicKernel {
    /// Creates a new kernel with the given weights in row-major order. The height of the kernel is
    /// determined by the amount of weights.
    ///
    /// # Panics
    /// * `weights` is empty.
    /// * `width` is zero.
    /// * The amount of weights is not a multiple of `width`.
    #[must_use]
    pub fn new(weights: impl Into<Vec<f32>>, width: usize) -> Self {
        let weights = weights.into();
        assert!(
            width > 0 && !weights.is_empty(),
            "kernels must not be empty"
        );
        assert_eq!(
            weights.len() % width,
            0,
            "the amount of weights must be a multiple of the width"
        );
        Self { weights, width }
    }

    /// Returns the weights of the kernel, in row-major order.
    #[must_use]
    pub fn weights(&self) -> &[f32] {
        &self.weights
    }

    /// Returns the weights of the kernel in row-major order. The size cannot be changed.
    #[must_use]
    pub fn weights_mut(&mut self) -> &mut [f32] {
        &mut self.weights
    }

    /// Returns this kernel scaled such that the sum of all weights is `1`, which preserves the
    /// brightness of images.
    ///
    /// The kernel is returned as is if its sum is `0`, since there is no way to scale it.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        let sum = self.sum();
        if sum != 0.0 {
            self.weights.iter_mut().for_each(|weight| *weight /= sum);
        }
        self
    }
}

impl Kernel for DynamicKernel {
    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.weights.len() / self.width
    }

    fn weight(&self, row: usize, column: usize) -> f32 {
        assert!(column < self.width, "column is outside of the kernel");
        self.weights[row * self.width + column]
    }
}

impl<const WIDTH: usize, const HEIGHT: usize> From<StaticKernel<WIDTH, HEIGHT>> for DynamicKernel {
    fn from(kernel: StaticKernel<WIDTH, HEIGHT>) -> Self {
        Self::new(kernel.weights.concat(), WIDTH)
    }
}

#[cfg(test)]
mod tests {
    use super::exp_negative;

    #[test]
    fn test_exp_is_precise() {
        for i in 0..70_000 {
            let x = f64::from(i) / 100.0;
            let expected = (-x).exp();
            assert!((exp_negative(x) - expected).abs() <= expected * 1e-9, "{x}");
        }
        assert_eq!(exp_negative(f64::INFINITY).to_bits(), 0);
    }
}
