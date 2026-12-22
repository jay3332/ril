//! Borrowed views of [`Image`]s.
//!
//! This module provides a way to read and modify subsets of images without needing a copy of the
//! entire image or its metadata. A view is to an [`Image`] what a slice is to a [`Vec`]:
//!
//! | Owned        | Borrowed            | Mutably borrowed       |
//! |--------------|---------------------|------------------------|
//! | [`Vec<T>`]   | `&[T]`              | `&mut [T]`             |
//! | [`Image<P>`] | [`ImageView<'_, P>`][ImageView] | [`ImageViewMut<'_, P>`][ImageViewMut] |
//!
//! Anything in this crate that only has to read an image accepts `impl Into<ImageView>`, which is
//! implemented for `&Image`, `&Frame`, and views themselves. This means that you can paste, filter,
//! resize, or encode a part of an image in the same way as you would with an entire image.
//!
//! # Example
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(8, 8, Rgb::black());
//!
//! // Coordinates are always relative to the view
//! let mut corner = image.view_mut(4, 4, 8, 8);
//! corner.draw(&Rectangle::at(0, 0).with_size(2, 2).with_fill(Rgb::white()));
//!
//! assert_eq!(image.pixel(4, 4), &Rgb::white());
//! assert_eq!(image.pixel(3, 3), &Rgb::black());
//!
//! // Views can be used in place of images, this does not copy the pixels beforehand
//! let mut other = Image::new(4, 4, Rgb::black());
//! other.paste(0, 0, image.view(4, 4, 8, 8));
//! assert_eq!(other.pixel(0, 0), &Rgb::white());
//! ```

use crate::pixel::convert_pixels;
use crate::{
    draw::Draw, filter::Filter, pixel::Alpha, BitPixel, Frame, Image, ImageFormat, Luma,
    OverlayMode, Paletted, Paletted8, Paste, Pixel, Result, TrueColor,
};
use std::{
    borrow::Cow,
    fs::File,
    io::{BufWriter, Write},
    num::NonZeroU32,
    ops::Range,
    path::Path,
    sync::Arc,
};

#[cfg(feature = "resize")]
use crate::ResizeAlgorithm;

/// The position of a view in the pixels that it borrows.
#[derive(Copy, Clone)]
struct Region {
    /// The index of the first pixel.
    start: usize,
    /// The index after the last pixel.
    end: usize,
    width: NonZeroU32,
    height: NonZeroU32,
}

/// Resolves the region with the given bounding box, in an image with the given dimensions and
/// amount of pixels between the start of each of its rows.
///
/// This returns `None` if the region is empty or not entirely inside of the image.
fn resolve_region(
    (width, height): (u32, u32),
    stride: usize,
    (x1, y1, x2, y2): (u32, u32, u32, u32),
) -> Option<Region> {
    if x2 > width || y2 > height {
        return None;
    }
    let width = NonZeroU32::new(x2.checked_sub(x1)?)?;
    let height = NonZeroU32::new(y2.checked_sub(y1)?)?;

    Some(Region {
        start: y1 as usize * stride + x1 as usize,
        end: (y2 as usize - 1) * stride + x2 as usize,
        width,
        height,
    })
}

#[cold]
#[track_caller]
pub(crate) fn invalid_region(dimensions: (u32, u32), region: (u32, u32, u32, u32)) -> ! {
    panic!(
        "view {region:?} is empty or extends outside of the image with dimensions {dimensions:?}"
    )
}

/// An immutable view of an image that allows read-only access to a subset of its pixels.
///
/// This is the `&[T]` analog for the [`Image`] struct. It is only made up of a reference to the
/// pixels and a few integers, so it is cheap to copy and should be passed around by value.
///
/// Views are created using [`Image::view`] and [`Image::as_view`]. See the [module-level
/// documentation][self] for more information.
pub struct ImageView<'img, P: Pixel> {
    /// Starts at the first pixel, and ends at the last pixel of the view. Pixels outside of the view
    /// are in between its rows, unless it is as wide as the image.
    data: &'img [P],
    /// The amount of pixels between the start of each row, which is the width of the owned image.
    stride: usize,
    width: NonZeroU32,
    height: NonZeroU32,
    format: ImageFormat,
    overlay: OverlayMode,
    palette: Option<&'img Arc<[P::Color]>>,
}

impl<P: Pixel> Copy for ImageView<'_, P> {}

#[allow(clippy::expl_impl_clone_on_copy)] // deriving this would state bounds on `P` as well
impl<P: Pixel> Clone for ImageView<'_, P> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'img, P: Pixel> ImageView<'img, P> {
    pub(crate) fn from_image(image: &'img Image<P>) -> Self {
        Self {
            data: &image.data,
            stride: image.width() as usize,
            width: image.width,
            height: image.height,
            format: image.format,
            overlay: image.overlay,
            palette: image.palette.as_ref(),
        }
    }

    /// Returns the width of the view.
    #[inline]
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width.get()
    }

    /// Returns the height of the view.
    #[inline]
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height.get()
    }

    /// Returns the dimensions of the view.
    #[inline]
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    /// Returns the encoding format of the image this is a view of.
    #[inline]
    #[must_use]
    pub const fn format(&self) -> ImageFormat {
        self.format
    }

    /// Returns the overlay mode of the image this is a view of.
    #[inline]
    #[must_use]
    pub const fn overlay_mode(&self) -> OverlayMode {
        self.overlay
    }

    /// Returns the palette of the image this is a view of, or `None` if there is no palette.
    #[inline]
    #[must_use]
    pub fn palette(&self) -> Option<&'img [P::Color]> {
        self.palette.map(|palette| &**palette)
    }

    pub(crate) const fn palette_arc(&self) -> Option<&'img Arc<[P::Color]>> {
        self.palette
    }

    /// Returns a reference of the pixel at the given coordinates, but only if it is in the view.
    #[inline]
    #[must_use]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<&'img P> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        self.data.get(y as usize * self.stride + x as usize)
    }

    /// Returns a reference of the pixel at the given coordinates.
    ///
    /// # Panics
    /// * The coordinates are outside of the view.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn pixel(&self, x: u32, y: u32) -> &'img P {
        self.get_pixel(x, y)
            .expect("coordinates are outside of the view")
    }

    /// Returns the given row of pixels.
    ///
    /// # Panics
    /// * `y` is outside of the view.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn row(&self, y: u32) -> &'img [P] {
        assert!(y < self.height(), "row is outside of the view");
        &self.data[y as usize * self.stride..][..self.width() as usize]
    }

    /// Iterates over each row of pixels in the view.
    #[must_use = "iterators are lazy and do nothing unless consumed"]
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = &'img [P]> + ExactSizeIterator {
        let width = self.width() as usize;
        // Not using `chunks_exact`, as the last row does not have to be as long as the stride
        self.data.chunks(self.stride).map(move |row| &row[..width])
    }

    /// Returns the pixels of the view as one contiguous slice, in row-major order.
    ///
    /// This borrows the pixels if all of them are already contiguous, which is always the case for
    /// views that are as wide as the image. Otherwise, the pixels are copied.
    #[must_use]
    pub fn data(&self) -> Cow<'img, [P]> {
        if self.stride == self.width() as usize || self.height() == 1 {
            return Cow::Borrowed(self.data);
        }

        let mut data = Vec::with_capacity(self.width() as usize * self.height() as usize);
        for row in self.rows() {
            data.extend_from_slice(row);
        }
        Cow::Owned(data)
    }

    /// Returns the bytes of all pixels in this view, which are only copied if they have to be.
    #[allow(dead_code)] // only used by encoders
    pub(crate) fn bytes(&self) -> Cow<'img, [u8]> {
        match self.data() {
            Cow::Borrowed(data) => P::slice_as_bytes(data),
            Cow::Owned(data) => Cow::Owned(P::slice_as_bytes(&data).into_owned()),
        }
    }

    /// Returns a view of a part of this view, but only if it is not empty and entirely inside of
    /// this view.
    ///
    /// See [`Self::view`] for what the arguments mean.
    #[must_use]
    pub fn get_view(&self, x1: u32, y1: u32, x2: u32, y2: u32) -> Option<Self> {
        let region = resolve_region(self.dimensions(), self.stride, (x1, y1, x2, y2))?;

        Some(Self {
            data: &self.data[region.start..region.end],
            width: region.width,
            height: region.height,
            ..*self
        })
    }

    /// Returns a view of a part of this view, from `(x1, y1)` up to but not including `(x2, y2)`.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of this view.
    #[must_use]
    #[track_caller]
    pub fn view(&self, x1: u32, y1: u32, x2: u32, y2: u32) -> Self {
        self.get_view(x1, y1, x2, y2)
            .unwrap_or_else(|| invalid_region(self.dimensions(), (x1, y1, x2, y2)))
    }

    /// Copies the pixels of this view into a new image.
    ///
    /// The palette is shared with the original image rather than copied.
    #[must_use]
    pub fn to_image(&self) -> Image<P> {
        let mut image = self.with_data(self.data().into_owned());
        image.palette = self.palette.cloned();
        image
    }

    /// Converts the pixels in this view into another pixel type, and copies them into a new image.
    ///
    /// # See Also
    /// * [`Image::convert`], which this is the same as except for not consuming the image
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// let image = Image::new(256, 256, Rgb::white());
    /// let converted: Image<Rgba> = image.view(0, 0, 32, 32).convert();
    ///
    /// assert_eq!(converted.pixel(0, 0), &Rgba::white());
    /// assert_eq!(converted.dimensions(), (32, 32));
    /// ```
    #[must_use]
    pub fn convert<T: Pixel + From<P>>(&self) -> Image<T> {
        self.with_data(convert_pixels(&self.data()))
    }

    /// Creates an image with the same dimensions and metadata as this view, except for the palette.
    pub(crate) fn with_data<T: Pixel>(&self, data: Vec<T>) -> Image<T> {
        assert_eq!(
            self.width() as usize * self.height() as usize,
            data.len(),
            "malformed data"
        );

        Image {
            width: self.width,
            height: self.height,
            data,
            format: self.format,
            overlay: self.overlay,
            palette: None,
        }
    }

    /// Applies the given [`Filter`] to this view, returning a new image.
    ///
    /// Filters treat the edges of the view as if they were the edges of the image, they never use the
    /// pixels around it.
    ///
    /// # Panics
    /// * The filter does not preserve the dimensions of the view.
    #[must_use]
    pub fn filtered<F: Filter<P>>(&self, filter: &F) -> Image<F::Output> {
        let filtered = filter.apply_image(*self);
        assert_eq!(
            self.dimensions(),
            filtered.dimensions(),
            "filters must preserve the dimensions of the image"
        );
        filtered
    }

    /// Resizes this view to the given dimensions using the given resizing algorithm, returning a new
    /// image.
    ///
    /// # Panics
    /// * `width` or `height` is zero.
    /// * The image would have more than `u32::MAX` pixels.
    ///
    /// # See Also
    /// * [`Image::resize`] for more information
    #[must_use]
    #[cfg(feature = "resize")]
    pub fn resized(&self, width: u32, height: u32, algorithm: ResizeAlgorithm) -> Image<P> {
        let new_width = NonZeroU32::new(width).expect("width must be non-zero");
        let new_height = NonZeroU32::new(height).expect("height must be non-zero");

        Image {
            width: new_width,
            height: new_height,
            data: crate::resize::resize(
                &self.data(),
                self.palette(),
                self.dimensions(),
                (width, height),
                algorithm,
            ),
            format: self.format,
            overlay: self.overlay,
            palette: self.palette.cloned(),
        }
    }

    /// Encodes the view with the given encoding and writes it to the given write buffer.
    ///
    /// # Errors
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    pub fn encode(&self, encoding: ImageFormat, dest: impl Write) -> Result<()> {
        encoding.run_encoder(*self, dest)
    }

    /// Saves the view with the given encoding to the given path.
    ///
    /// # Errors
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    pub fn save(&self, encoding: ImageFormat, path: impl AsRef<Path>) -> Result<()> {
        // Some encoders write a few bytes at a time, which is very slow on an unbuffered file.
        let mut file = BufWriter::new(File::create(path)?);
        self.encode(encoding, &mut file)?;
        // Dropping a `BufWriter` ignores errors, so flush explicitly.
        file.flush()?;
        Ok(())
    }

    /// Saves the view to the given path, inferring the encoding from the path/filename extension.
    ///
    /// # Errors
    /// * Could not infer encoding format.
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    pub fn save_inferred(&self, path: impl AsRef<Path>) -> Result<()> {
        match ImageFormat::from_path(path.as_ref())? {
            ImageFormat::Unknown => Err(crate::Error::UnknownEncodingFormat),
            encoding => self.save(encoding, path),
        }
    }
}

impl<C: TrueColor> ImageView<'_, Paletted8<C>> {
    /// Returns the color of the pixel at the given coordinates, by looking it up in the palette.
    ///
    /// # Panics
    /// * The coordinates are outside of the view.
    /// * The image has no palette, or the pixel is not a valid index into it.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn color_at(&self, x: u32, y: u32) -> C {
        self.pixel(x, y)
            .color(self.palette().expect("paletted image must have a palette"))
    }
}

/// A mutable view of an image that allows read-write access to a subset of its pixels.
///
/// This is the `&mut [T]` analog for the [`Image`] struct. Everything that is drawn is drawn on one
/// of these, so all coordinates are relative to the view and anything outside of it is cut off.
///
/// Views are created using [`Image::view_mut`] and [`Image::as_view_mut`]. See the [module-level
/// documentation][self] for more information.
///
/// # Note
/// Unlike [`ImageView`], this cannot be copied, since there may only be one mutable reference to a
/// pixel. Use [`Self::as_view_mut`] to temporarily borrow from this view instead, or
/// [`Self::split_at_row`] to modify different parts of an image at the same time.
pub struct ImageViewMut<'img, P: Pixel> {
    data: &'img mut [P],
    stride: usize,
    width: NonZeroU32,
    height: NonZeroU32,
    format: ImageFormat,
    overlay: OverlayMode,
    palette: Option<&'img Arc<[P::Color]>>,
}

impl<'img, P: Pixel> ImageViewMut<'img, P> {
    pub(crate) fn from_image(image: &'img mut Image<P>) -> Self {
        Self {
            stride: image.width() as usize,
            data: &mut image.data,
            width: image.width,
            height: image.height,
            format: image.format,
            overlay: image.overlay,
            palette: image.palette.as_ref(),
        }
    }

    /// Returns the width of the view.
    #[inline]
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width.get()
    }

    /// Returns the height of the view.
    #[inline]
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height.get()
    }

    /// Returns the dimensions of the view.
    #[inline]
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    /// Returns the overlay mode that is used when drawing on this view. This is the overlay mode of
    /// the image by default.
    #[inline]
    #[must_use]
    pub const fn overlay_mode(&self) -> OverlayMode {
        self.overlay
    }

    /// Returns the same view with its overlay mode set to the given value. This does not change the
    /// overlay mode of the image.
    #[must_use]
    pub const fn with_overlay_mode(self, mode: OverlayMode) -> Self {
        Self {
            overlay: mode,
            ..self
        }
    }

    /// Returns the palette of the image this is a view of, or `None` if there is no palette.
    #[inline]
    #[must_use]
    pub fn palette(&self) -> Option<&[P::Color]> {
        self.palette.map(|palette| &**palette)
    }

    /// Borrows this as an immutable view.
    #[must_use]
    pub const fn as_view(&self) -> ImageView<'_, P> {
        ImageView {
            data: &*self.data,
            stride: self.stride,
            width: self.width,
            height: self.height,
            format: self.format,
            overlay: self.overlay,
            palette: self.palette,
        }
    }

    /// Converts this into an immutable view that lives for as long as this view does.
    #[must_use]
    pub const fn into_view(self) -> ImageView<'img, P> {
        ImageView {
            data: self.data,
            stride: self.stride,
            width: self.width,
            height: self.height,
            format: self.format,
            overlay: self.overlay,
            palette: self.palette,
        }
    }

    /// Mutably borrows from this view, without consuming it.
    #[must_use]
    pub const fn as_view_mut(&mut self) -> ImageViewMut<'_, P> {
        ImageViewMut {
            data: self.data,
            stride: self.stride,
            width: self.width,
            height: self.height,
            format: self.format,
            overlay: self.overlay,
            palette: self.palette,
        }
    }

    /// Returns an immutable view of a part of this view.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of this view.
    ///
    /// # See Also
    /// * [`ImageView::view`] for what the arguments mean
    #[must_use]
    #[track_caller]
    pub fn view(&self, x1: u32, y1: u32, x2: u32, y2: u32) -> ImageView<'_, P> {
        self.as_view().view(x1, y1, x2, y2)
    }

    /// Returns a mutable view of a part of this view, but only if it is not empty and entirely
    /// inside of this view.
    ///
    /// # See Also
    /// * [`ImageView::view`] for what the arguments mean
    #[must_use]
    pub fn get_view_mut(
        &mut self,
        x1: u32,
        y1: u32,
        x2: u32,
        y2: u32,
    ) -> Option<ImageViewMut<'_, P>> {
        self.as_view_mut().into_view_mut(x1, y1, x2, y2)
    }

    /// Consumes this view and returns a part of it, but only if it is not empty and entirely inside
    /// of this view. Unlike [`Self::get_view_mut`], the result can outlive this view.
    ///
    /// # See Also
    /// * [`ImageView::view`] for what the arguments mean
    #[must_use]
    pub fn into_view_mut(self, x1: u32, y1: u32, x2: u32, y2: u32) -> Option<Self> {
        let region = resolve_region(self.dimensions(), self.stride, (x1, y1, x2, y2))?;

        Some(Self {
            data: &mut self.data[region.start..region.end],
            width: region.width,
            height: region.height,
            ..self
        })
    }

    /// Returns a mutable view of a part of this view.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of this view.
    ///
    /// # See Also
    /// * [`ImageView::view`] for what the arguments mean
    #[must_use]
    #[track_caller]
    pub fn view_mut(&mut self, x1: u32, y1: u32, x2: u32, y2: u32) -> ImageViewMut<'_, P> {
        let dimensions = self.dimensions();
        self.get_view_mut(x1, y1, x2, y2)
            .unwrap_or_else(|| invalid_region(dimensions, (x1, y1, x2, y2)))
    }

    /// Splits this view into two, with the first one having all rows above `y`, and the second one
    /// having the rest. Both of them can be modified at the same time, for example on different
    /// threads.
    ///
    /// # Panics
    /// * Either of the views would be empty.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// let mut image = Image::new(4, 4, Luma::new(0));
    /// let (mut top, mut bottom) = image.as_view_mut().split_at_row(2);
    ///
    /// std::thread::scope(|scope| {
    ///     scope.spawn(|| top.fill(Luma::new(1)));
    ///     scope.spawn(|| bottom.fill(Luma::new(2)));
    /// });
    ///
    /// assert_eq!(image.pixel(0, 1), &Luma::new(1));
    /// assert_eq!(image.pixel(0, 2), &Luma::new(2));
    /// ```
    #[must_use]
    pub fn split_at_row(self, y: u32) -> (Self, Self) {
        let (Some(top_height), Some(bottom_height)) = (
            NonZeroU32::new(y),
            self.height().checked_sub(y).and_then(NonZeroU32::new),
        ) else {
            panic!(
                "cannot split a view with a height of {} at row {y}",
                self.height()
            )
        };

        let (top, bottom) = self.data.split_at_mut(y as usize * self.stride);
        // The last row of a view ends with the view
        let top_len = (y as usize - 1) * self.stride + self.width.get() as usize;

        let split = |data, height| Self {
            data,
            height,
            stride: self.stride,
            width: self.width,
            format: self.format,
            overlay: self.overlay,
            palette: self.palette,
        };
        (
            split(&mut top[..top_len], top_height),
            split(bottom, bottom_height),
        )
    }

    /// Returns a reference of the pixel at the given coordinates, but only if it is in the view.
    #[inline]
    #[must_use]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<&P> {
        self.as_view().get_pixel(x, y)
    }

    /// Returns a reference of the pixel at the given coordinates.
    ///
    /// # Panics
    /// * The coordinates are outside of the view.
    #[inline]
    #[must_use]
    #[track_caller]
    pub fn pixel(&self, x: u32, y: u32) -> &P {
        self.as_view().pixel(x, y)
    }

    /// Returns a mutable reference to the pixel at the given coordinates, but only if it is in the
    /// view.
    #[inline]
    #[must_use]
    pub fn get_pixel_mut(&mut self, x: u32, y: u32) -> Option<&mut P> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        self.data.get_mut(y as usize * self.stride + x as usize)
    }

    /// Returns a mutable reference to the pixel at the given coordinates.
    ///
    /// # Panics
    /// * The coordinates are outside of the view.
    #[inline]
    #[track_caller]
    pub fn pixel_mut(&mut self, x: u32, y: u32) -> &mut P {
        self.get_pixel_mut(x, y)
            .expect("coordinates are outside of the view")
    }

    /// Sets the pixel at the given coordinates to the given pixel.
    ///
    /// # Panics
    /// * The coordinates are outside of the view.
    #[inline]
    #[track_caller]
    pub fn set_pixel(&mut self, x: u32, y: u32, pixel: P) {
        *self.pixel_mut(x, y) = pixel;
    }

    /// Overlays the pixel at the given coordinates with the given pixel according to the overlay
    /// mode of this view.
    ///
    /// If the pixel is outside of the view, nothing occurs.
    #[inline]
    pub fn overlay_pixel(&mut self, x: u32, y: u32, pixel: P) {
        self.overlay_pixel_with_mode(x, y, pixel, self.overlay);
    }

    /// Overlays the pixel at the given coordinates with the given pixel according to the specified
    /// overlay mode.
    ///
    /// If the pixel is outside of the view, nothing occurs.
    #[inline]
    pub fn overlay_pixel_with_mode(&mut self, x: u32, y: u32, pixel: P, mode: OverlayMode) {
        if let Some(target) = self.get_pixel_mut(x, y) {
            *target = target.overlay(pixel, mode);
        }
    }

    /// Overlays the pixel at the given coordinates with the given alpha intensity. This is usually
    /// used for anti-aliasing.
    ///
    /// If the pixel is outside of the view, nothing occurs.
    #[inline]
    pub fn overlay_pixel_with_alpha(
        &mut self,
        x: u32,
        y: u32,
        pixel: P,
        mode: OverlayMode,
        alpha: u8,
    ) {
        if let Some(target) = self.get_pixel_mut(x, y) {
            *target = target.overlay_with_alpha(pixel, mode, alpha);
        }
    }

    /// Iterates over each row of pixels in the view.
    #[must_use = "iterators are lazy and do nothing unless consumed"]
    pub fn rows(&self) -> impl DoubleEndedIterator<Item = &[P]> + ExactSizeIterator {
        self.as_view().rows()
    }

    /// Mutably iterates over each row of pixels in the view.
    #[must_use = "iterators are lazy and do nothing unless consumed"]
    pub fn rows_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut [P]> + ExactSizeIterator {
        let width = self.width() as usize;
        self.data
            .chunks_mut(self.stride)
            .map(move |row| &mut row[..width])
    }

    /// Returns the pixels in the given range of a row. Anything outside of the view is left out.
    pub(crate) fn row_range_mut(&mut self, x: Range<u32>, y: u32) -> &mut [P] {
        let end = x.end.min(self.width());
        if y >= self.height() || x.start >= end {
            return &mut [];
        }
        let start = y as usize * self.stride;
        &mut self.data[start + x.start as usize..start + end as usize]
    }

    /// Sets every pixel in the view to the given pixel.
    pub fn fill(&mut self, pixel: P) {
        self.rows_mut().for_each(|row| row.fill(pixel));
    }

    /// Calls the given function on each pixel in the view. The function takes the x and y
    /// coordinates followed by a mutable reference to the pixel.
    pub fn map_in_place(&mut self, f: impl Fn(u32, u32, &mut P)) {
        for (row, y) in self.rows_mut().zip(0..) {
            for (pixel, x) in row.iter_mut().zip(0..) {
                f(x, y, pixel);
            }
        }
    }

    /// Draws an object or shape onto this view.
    pub fn draw(&mut self, entity: &(impl Draw<P> + ?Sized)) {
        entity.draw(self);
    }

    /// Pastes the given image onto this view at the given x and y coordinates.
    /// This is a shorthand for using the [`Self::draw`] method with [`Paste`].
    pub fn paste<'a>(&mut self, x: u32, y: u32, image: impl Into<ImageView<'a, P>>)
    where
        P: 'a,
    {
        self.draw(&Paste::new(image).with_position(x, y));
    }

    /// Pastes the given image onto this view at the given x and y coordinates, masked with the given
    /// masking image.
    ///
    /// # Panics
    /// * The mask has different dimensions than the image.
    ///
    /// # See Also
    /// * [`Image::paste_with_mask`] for more information
    pub fn paste_with_mask<'a, 'b>(
        &mut self,
        x: u32,
        y: u32,
        image: impl Into<ImageView<'a, P>>,
        mask: impl Into<ImageView<'b, BitPixel>>,
    ) where
        P: 'a,
    {
        self.draw(&Paste::new(image).with_position(x, y).with_mask(mask));
    }

    /// Masks the alpha values of this view with the luminance values of the given single-channel
    /// [`Luma`] image.
    ///
    /// # Panics
    /// * The masking image has different dimensions from this view.
    pub fn mask_alpha<'a>(&mut self, mask: impl Into<ImageView<'a, Luma>>)
    where
        P: Alpha,
    {
        let mask = mask.into();
        assert_eq!(
            self.dimensions(),
            mask.dimensions(),
            "Masking image with dimensions {:?} must have the \
            same dimensions as this image with dimensions {:?}",
            mask.dimensions(),
            self.dimensions()
        );

        for (row, mask) in self.rows_mut().zip(mask.rows()) {
            for (pixel, mask) in row.iter_mut().zip(mask) {
                *pixel = pixel.with_alpha(mask.value());
            }
        }
    }

    /// Applies the given [`Filter`] to this view in place.
    ///
    /// Filters treat the edges of the view as if they were the edges of the image, they never use the
    /// pixels around it.
    ///
    /// # Panics
    /// * The filter does not preserve the dimensions of the view.
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::<Rgb>::open("sample.png")?;
    ///
    /// // Only blur a part of the image
    /// image
    ///     .view_mut(64, 64, 128, 128)
    ///     .apply_filter(&GaussianBlur::new(5.0));
    /// # Ok(())
    /// # }
    /// ```
    pub fn apply_filter(&mut self, filter: &impl Filter<P, Output = P>) {
        let filtered = self.as_view().filtered(filter);
        for (row, filtered) in self.rows_mut().zip(filtered.rows()) {
            row.copy_from_slice(filtered);
        }
    }

    /// Mirrors, or flips this view horizontally (about the y-axis) in place.
    pub fn mirror(&mut self) {
        self.rows_mut().for_each(<[P]>::reverse);
    }

    /// Flips this view vertically (about the x-axis) in place.
    pub fn flip(&mut self) {
        let mut rows = self.rows_mut();
        while let (Some(top), Some(bottom)) = (rows.next(), rows.next_back()) {
            top.swap_with_slice(bottom);
        }
    }
}

impl<'img, P: Pixel> From<&'img Image<P>> for ImageView<'img, P> {
    fn from(image: &'img Image<P>) -> Self {
        Self::from_image(image)
    }
}

impl<'img, P: Pixel> From<&'img Frame<P>> for ImageView<'img, P> {
    fn from(frame: &'img Frame<P>) -> Self {
        Self::from_image(frame.image())
    }
}

impl<'img, P: Pixel> From<&'img ImageViewMut<'_, P>> for ImageView<'img, P> {
    fn from(view: &'img ImageViewMut<'_, P>) -> Self {
        view.as_view()
    }
}

impl<'img, P: Pixel> From<ImageViewMut<'img, P>> for ImageView<'img, P> {
    fn from(view: ImageViewMut<'img, P>) -> Self {
        view.into_view()
    }
}

impl<'img, P: Pixel> From<&'img mut Image<P>> for ImageViewMut<'img, P> {
    fn from(image: &'img mut Image<P>) -> Self {
        Self::from_image(image)
    }
}

impl<P: Pixel> From<ImageView<'_, P>> for Image<P> {
    fn from(view: ImageView<'_, P>) -> Self {
        view.to_image()
    }
}

impl<P: Pixel> std::fmt::Debug for ImageView<'_, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The pixels are left out on purpose, as there are usually far too many of them
        f.debug_struct("ImageView")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl<P: Pixel> std::fmt::Debug for ImageViewMut<'_, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageViewMut")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}
