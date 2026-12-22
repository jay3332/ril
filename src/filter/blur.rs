//! Filters that blur images, or are based on blurs.

use super::{
    apply_to_neighborhood,
    convolution::{convolve_axes, store_row, unweight_row, AlphaMode},
    kernel::gaussian_weights,
    Filter,
};
use crate::{pixel::Channels, Image, ImageView};

/// A Gaussian blur, which is a smooth blur that looks like the image is out of focus.
///
/// This blurs each axis separately, which is a lot faster than using a [`Convolution`] and gives the
/// same result.
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// Image::<Rgb>::open("sample.png")?
///     .filtered(&GaussianBlur::new(4.0))
///     .save_inferred("blurred.png")?;
/// # Ok(())
/// # }
/// ```
///
/// # See Also
/// * [`BoxBlur`] for a blur that is faster, but not as smooth
///
/// [`Convolution`]: super::Convolution
#[derive(Clone, Debug, PartialEq)]
pub struct GaussianBlur {
    weights: Vec<f32>,
}

impl GaussianBlur {
    /// Creates a new blur, where `sigma` is the standard deviation in pixels. Larger values result in
    /// a stronger blur, and `0` does not change the image.
    ///
    /// # Panics
    /// * `sigma` is negative or not finite.
    #[must_use]
    pub fn new(sigma: f32) -> Self {
        Self {
            weights: gaussian_weights(sigma),
        }
    }

    fn radius(&self) -> u32 {
        self.weights.len() as u32 / 2
    }
}

impl<P: Channels> Filter<P> for GaussianBlur {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        let radius = self.radius();
        apply_to_neighborhood(self, image, (x, y), (radius, radius, radius, radius))
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let mut data = Vec::with_capacity(image.width() as usize * image.height() as usize);
        convolve_axes(image, &self.weights, |y, sums| {
            store_row(sums, image.row(y), AlphaMode::Weighted, 0.0, &mut data);
        });
        image.with_data(data)
    }
}

/// Sharpens an image by comparing it to a blurred version of itself, and increasing the difference
/// between them.
///
/// The alpha channel is not changed.
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// Image::<Rgb>::open("sample.png")?
///     .filtered(&UnsharpMask::new(2.0, 1.0).with_threshold(3))
///     .save_inferred("sharpened.png")?;
/// # Ok(())
/// # }
/// ```
///
/// # See Also
/// * [`Convolution::sharpen`][super::Convolution::sharpen] for only sharpening the smallest details,
///   which is faster
#[derive(Clone, Debug, PartialEq)]
pub struct UnsharpMask {
    blur: GaussianBlur,
    amount: f32,
    threshold: u8,
}

impl UnsharpMask {
    /// Creates a new unsharp mask. `sigma` is the standard deviation of the blur in pixels, which
    /// should be larger the larger the details to sharpen are. `amount` is how much to sharpen the
    /// image by, with `1` being the usual amount and `0` not changing the image.
    ///
    /// # Panics
    /// * `sigma` is negative or not finite.
    #[must_use]
    pub fn new(sigma: f32, amount: f32) -> Self {
        Self {
            blur: GaussianBlur::new(sigma),
            amount,
            threshold: 0,
        }
    }

    /// Only sharpens channels which differ by at least the given value from the blurred image. This
    /// can be used to not sharpen noise. The default is `0`, which sharpens everything.
    #[must_use]
    pub const fn with_threshold(mut self, threshold: u8) -> Self {
        self.threshold = threshold;
        self
    }
}

impl<P: Channels> Filter<P> for UnsharpMask {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        let radius = self.blur.radius();
        apply_to_neighborhood(self, image, (x, y), (radius, radius, radius, radius))
    }

    #[allow(clippy::suboptimal_flops)] // `mul_add` can be a slow function call
    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let threshold = f32::from(self.threshold);
        let mut data = Vec::with_capacity(image.width() as usize * image.height() as usize);

        convolve_axes(image, &self.blur.weights, |y, sums| {
            let source = image.row(y);
            unweight_row::<P>(sums);

            for (blurred, source) in sums.chunks_exact_mut(P::CHANNELS).zip(source) {
                for (value, &source) in blurred.iter_mut().zip(source.as_bytes().as_ref()) {
                    let source = f32::from(source);
                    let difference = source - *value;
                    *value = if difference.abs() >= threshold {
                        source + difference * self.amount
                    } else {
                        source
                    };
                }
            }
            store_row(sums, source, AlphaMode::Preserved, 0.0, &mut data);
        });
        image.with_data(data)
    }
}

/// A box blur, which averages all pixels in a square around each pixel.
///
/// The time this takes does not depend on the radius, which makes this a lot faster than other blurs
/// for large ones. Applying it three times in a row looks close to a [`GaussianBlur`].
///
/// # Example
/// ```no_run
/// # use ril::prelude::*;
/// # fn main() -> ril::Result<()> {
/// Image::<Rgb>::open("sample.png")?
///     .filtered(&BoxBlur::new(20))
///     .save_inferred("blurred.png")?;
/// # Ok(())
/// # }
/// ```
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BoxBlur {
    radius: u32,
}

impl BoxBlur {
    /// The largest possible radius. Sums of pixels could overflow with anything larger.
    pub const MAX_RADIUS: u32 = 32_767;

    /// Creates a new blur. Each side of the square is `radius * 2 + 1` pixels long, so a radius of
    /// `0` does not change the image.
    ///
    /// # Panics
    /// * `radius` is larger than [`Self::MAX_RADIUS`].
    #[must_use]
    pub const fn new(radius: u32) -> Self {
        assert!(radius <= Self::MAX_RADIUS, "radius is too large");
        Self { radius }
    }

    /// Calculates the sum of the pixels around each pixel in a row.
    fn sum_row<P: Channels>(self, row: &[P], channels: &mut [u32], sums: &mut [u32]) {
        for (dest, pixel) in channels.chunks_exact_mut(P::CHANNELS).zip(row) {
            let bytes = pixel.as_bytes();
            for (dest, &byte) in dest.iter_mut().zip(bytes.as_ref()) {
                *dest = u32::from(byte);
            }
            if P::HAS_ALPHA {
                let (alpha, colors) = dest.split_last_mut().unwrap();
                for color in colors {
                    *color *= *alpha;
                }
            }
        }

        let (radius, last) = (self.radius as usize, row.len() - 1);
        for channel in 0..P::CHANNELS {
            let get = |x: usize| channels[x * P::CHANNELS + channel];

            // Everything to the left of the image is the same as the first pixel
            let mut sum = get(0) * self.radius;
            sum += (0..=radius).map(|x| get(x.min(last))).sum::<u32>();
            for x in 0..row.len() {
                sums[x * P::CHANNELS + channel] = sum;
                sum += get((x + radius + 1).min(last));
                sum -= get(x.saturating_sub(radius));
            }
        }
    }
}

impl<P: Channels> Filter<P> for BoxBlur {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        let radius = self.radius;
        apply_to_neighborhood(self, image, (x, y), (radius, radius, radius, radius))
    }

    // Sums are smaller than 2^53, and `mul_add` can be a slow function call
    #[allow(clippy::cast_precision_loss, clippy::suboptimal_flops)]
    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let row_len = image.width() as usize * P::CHANNELS;
        let (radius, last) = (self.radius as usize, image.height() as usize - 1);

        // The sums of all rows that are currently covered. Row `y` is stored at `y % capacity`.
        let capacity = (radius * 2 + 1).min(last + 1);
        let mut row_sums = vec![0; row_len * capacity];
        let range = |y: usize| (y % capacity) * row_len..(y % capacity + 1) * row_len;

        let mut channels = vec![0; row_len];
        let mut totals = vec![0_u64; row_len];
        for y in 0..=radius.min(last) {
            let sums = &mut row_sums[range(y)];
            self.sum_row(image.row(y as u32), &mut channels, sums);

            // The first and last rows are repeated for everything outside of the image
            let mut count = 1;
            if y == 0 {
                count += radius;
            }
            if y == last {
                count += radius.saturating_sub(last);
            }
            for (total, &sum) in totals.iter_mut().zip(&*sums) {
                *total += u64::from(sum) * count as u64;
            }
        }

        let area = f64::from(self.radius * 2 + 1).powi(2);
        let mut data = Vec::with_capacity(image.width() as usize * image.height() as usize);
        for y in 0..=last {
            data.extend(totals.chunks_exact(P::CHANNELS).map(|totals| {
                let mut bytes = [0; 4];
                let bytes = &mut bytes[..P::CHANNELS];
                // Colors are weighted by their alpha
                let factor = if P::HAS_ALPHA {
                    1.0 / (totals[P::CHANNELS - 1].max(1) as f64)
                } else {
                    1.0 / area
                };
                for (byte, &total) in bytes.iter_mut().zip(totals) {
                    *byte = (total as f64 * factor + 0.5) as u8;
                }
                if P::HAS_ALPHA {
                    bytes[P::CHANNELS - 1] = (totals[P::CHANNELS - 1] as f64 / area + 0.5) as u8;
                }
                P::from_bytes(bytes)
            }));

            let (added, removed) = ((y + radius + 1).min(last), y.saturating_sub(radius));
            for (total, &sum) in totals.iter_mut().zip(&row_sums[range(removed)]) {
                *total -= u64::from(sum);
            }
            if y + radius < last {
                // This could replace the row that was just removed
                let sums = &mut row_sums[range(added)];
                self.sum_row(image.row(added as u32), &mut channels, sums);
            }
            for (total, &sum) in totals.iter_mut().zip(&row_sums[range(added)]) {
                *total += u64::from(sum);
            }
        }
        image.with_data(data)
    }
}
