//! Filters that can be applied on images.
//!
//! Use [`Image::filtered`] and [`Image::apply_filter`] to apply a filter to an image, or the methods
//! on views with the same names to only filter a part of one.
//!
//! | Filter                       | Effect                                                       |
//! |------------------------------|--------------------------------------------------------------|
//! | [`GaussianBlur`]             | Smooth blur                                                  |
//! | [`BoxBlur`]                  | Blur that takes the same time for any radius                 |
//! | [`Median`]                   | Removes noise without blurring edges                         |
//! | [`Convolution::sharpen`]     | Sharpens the smallest details                                |
//! | [`UnsharpMask`]              | Sharpens details of any size                                 |
//! | [`Sobel`]                    | Finds edges                                                  |
//! | [`Convolution::edges`]       | Finds edges, including thin lines and noise                  |
//! | [`Convolution::emboss`]      | Makes an image look like it is raised from its surface       |
//! | [`Convolution`]              | Anything else that is a weighted sum of the pixels around it |
//! | [`Mask`]                     | Only applies another filter where a mask is on               |
//!
//! # Convolutions
//! [`Convolution`] applies any [`Kernel`], which is a matrix of weights:
//!
//! * [`StaticKernel`] has a size that is known at compile time. All of its methods are `const`, so
//!   kernels can be entirely evaluated at compile time.
//! * [`DynamicKernel`] has a size that is only known at runtime.
//!
//! # Example
//! ```
//! # use ril::prelude::*;
//! // This is calculated at compile time
//! const BLUR: Convolution<StaticKernel<5, 5>> = Convolution::new(StaticKernel::gaussian(1.0));
//!
//! let image = Image::from_fn(32, 32, |x, y| Rgb::new(x as u8 * 8, y as u8 * 8, 0));
//! let blurred = image.filtered(&BLUR);
//!
//! // Kernels do not depend on the type of the pixels
//! let grayscale = image.convert::<Luma>().filtered(&BLUR);
//! ```
//!
//! [`Image::filtered`]: crate::Image::filtered
//! [`Image::apply_filter`]: crate::Image::apply_filter

mod blur;
mod convolution;
mod kernel;
mod median;

pub use blur::{BoxBlur, GaussianBlur, UnsharpMask};
pub use convolution::{Convolution, Sobel};
pub use kernel::{DynamicKernel, Kernel, StaticKernel};
pub use median::Median;

use crate::{BitPixel, Image, ImageView, Pixel};

/// An image filter that can be applied to images with pixels of type `P`.
///
/// Filters make the following guarantees:
/// * They preserve the image dimensions.
/// * They modify single pixels at a time. They can use surrounding pixels for context, but they
///   cannot modify them.
///
/// # Example
/// This implements a filter which keeps the darkest out of each pixel and the one to its left:
///
/// ```
/// use ril::{filter::Filter, prelude::*};
///
/// struct Darkest;
///
/// impl Filter<Luma> for Darkest {
///     type Output = Luma;
///
///     fn apply_pixel(&self, image: ImageView<'_, Luma>, x: u32, y: u32) -> Luma {
///         let left = image.pixel(x.saturating_sub(1), y);
///         let pixel = image.pixel(x, y);
///         Luma::new(pixel.value().min(left.value()))
///     }
/// }
///
/// let image = Image::from_pixels(3, [5, 9, 7].map(Luma::new));
/// assert_eq!(image.filtered(&Darkest).data(), [5, 5, 7].map(Luma::new));
/// ```
pub trait Filter<P: Pixel> {
    /// The pixel type of the output image.
    type Output: Pixel;

    /// Returns what the pixel at the given coordinates is after applying the filter.
    ///
    /// Prefer [`Self::apply_image`] if you need more than a few pixels, as it can be far faster.
    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output;

    /// Applies the filter to every pixel of the given image.
    ///
    /// The result must be the same as calling [`Self::apply_pixel`] on each pixel, which is what
    /// this does by default. Implement this if there is a faster way to filter an entire image.
    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        let (width, height) = image.dimensions();
        let mut data = Vec::with_capacity(width as usize * height as usize);
        for y in 0..height {
            data.extend((0..width).map(|x| self.apply_pixel(image, x, y)));
        }
        image.with_data(data)
    }
}

impl<P: Pixel, F: Filter<P> + ?Sized> Filter<P> for &F {
    type Output = F::Output;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        (**self).apply_pixel(image, x, y)
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        (**self).apply_image(image)
    }
}

/// Filters a single pixel by only applying the filter to the pixels around it. `(left, up, right,
/// down)` is how far away from it the pixels that affect it can be.
fn apply_to_neighborhood<P: Pixel, F: Filter<P>>(
    filter: &F,
    image: ImageView<'_, P>,
    (x, y): (u32, u32),
    (left, up, right, down): (u32, u32, u32, u32),
) -> F::Output {
    let (x1, y1) = (x.saturating_sub(left), y.saturating_sub(up));
    // If this is cut off then so is the image, hence extending the edges gives the same result
    let x2 = x.saturating_add(right).saturating_add(1).min(image.width());
    let y2 = y.saturating_add(down).saturating_add(1).min(image.height());

    *filter
        .apply_image(image.view(x1, y1, x2, y2))
        .pixel(x - x1, y - y1)
}

/// An identity filter. This filter does not modify the image in any way.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity;

impl<P: Pixel> Filter<P> for Identity {
    type Output = P;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        *image.pixel(x, y)
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        image.to_image()
    }
}

/// A filter which applies the given filter only to the given mask.
///
/// This filter is useful for applying effects to specific parts of an image, such as blurring or
/// sharpening while leaving other parts unchanged. To filter a rectangular part of an image, use
/// [`ImageViewMut::apply_filter`][crate::ImageViewMut::apply_filter] instead, which is faster.
///
/// # Panics
/// This filter will panic if the mask is not the same size as the image being filtered.
#[derive(Copy, Clone, Debug)]
pub struct Mask<'mask, F> {
    /// The filter to apply.
    pub filter: F,
    /// The mask to apply the filter to. Pixels are only filtered if they are on in the mask.
    pub mask: ImageView<'mask, BitPixel>,
}

impl<'mask, F> Mask<'mask, F> {
    /// Creates a new mask filter.
    #[must_use]
    pub fn new(filter: F, mask: impl Into<ImageView<'mask, BitPixel>>) -> Self {
        Self {
            filter,
            mask: mask.into(),
        }
    }

    fn check_dimensions<P: Pixel>(&self, image: ImageView<'_, P>) {
        assert_eq!(
            self.mask.dimensions(),
            image.dimensions(),
            "the mask must have the same dimensions as the image"
        );
    }
}

impl<P: Pixel, F: Filter<P>> Filter<P> for Mask<'_, F>
where
    F::Output: From<P>,
{
    type Output = F::Output;

    fn apply_pixel(&self, image: ImageView<'_, P>, x: u32, y: u32) -> Self::Output {
        self.check_dimensions(image);
        if self.mask.pixel(x, y).value() {
            self.filter.apply_pixel(image, x, y)
        } else {
            (*image.pixel(x, y)).into()
        }
    }

    fn apply_image(&self, image: ImageView<'_, P>) -> Image<Self::Output> {
        self.check_dimensions(image);

        let mut output = self.filter.apply_image(image);
        let originals = image.rows().zip(self.mask.rows());
        for (output, (original, mask)) in output.as_view_mut().rows_mut().zip(originals) {
            for ((output, original), mask) in output.iter_mut().zip(original).zip(mask) {
                if !mask.value() {
                    *output = (*original).into();
                }
            }
        }
        output
    }
}
