#![allow(clippy::wildcard_imports)]

use crate::{
    draw::Draw,
    error::{Error, Result},
    fill::{Fill, IntoFill},
    format::ImageFormat,
    palette::{PaletteMap, PaletteResolver, Resolved},
    pixel::*,
    view::{ImageView, ImageViewMut},
};

#[cfg(feature = "resize")]
use crate::ResizeAlgorithm;

use crate::filter::Filter;
use num_traits::{SaturatingAdd, SaturatingSub};
use std::{
    fmt::{self, Display},
    fs::File,
    io::{Read, Write},
    num::NonZeroU32,
    ops::Not,
    path::Path,
    sync::Arc,
};

/// The behavior to use when overlaying images on top of each other.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum OverlayMode {
    /// Replace alpha values with the alpha values of the overlay image. This is the default
    /// behavior.
    #[default]
    Replace,
    /// Merge the alpha values of overlay image with the alpha values of the base image.
    Merge,
}

impl Display for OverlayMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Merge => write!(f, "merge"),
            Self::Replace => write!(f, "replace"),
        }
    }
}

/// A high-level image representation.
///
/// This represents a static, single-frame image.
/// See [`crate::ImageSequence`] for information on opening animated or multi-frame images.
#[derive(Clone)]
pub struct Image<P: Pixel> {
    pub(crate) width: NonZeroU32,
    pub(crate) height: NonZeroU32,
    /// A 1-dimensional vector of pixels representing all pixels in the image. This is shaped
    /// according to the image's width and height to form the image.
    ///
    /// This is private so that its length always equals `width * height`. Encoders hand this buffer
    /// to native code along with the dimensions, so a mismatch would be a memory safety issue.
    pub(crate) data: Vec<P>,
    pub(crate) format: ImageFormat,
    pub(crate) overlay: OverlayMode,
    pub(crate) palette: Option<Arc<[P::Color]>>,
}

macro_rules! assert_nonzero {
    ($width:expr) => {{
        debug_assert_ne!($width, 0, "width must be non-zero");
    }};
    ($width:expr, $height:expr) => {{
        assert_nonzero!($width);
        debug_assert_ne!($height, 0, "height must be non-zero");
    }};
}

/// Resolves the dimensions of `len` pixels laid out in rows of `width`.
fn shape_pixels(width: u32, len: usize) -> (NonZeroU32, NonZeroU32) {
    let width = NonZeroU32::new(width).expect("width must be non-zero");
    let len = u32::try_from(len).expect("image has too many pixels");
    assert_eq!(
        len % width,
        0,
        "length of pixels must be a multiple of the image width",
    );

    let height = NonZeroU32::new(len / width).expect("image must have at least one pixel");
    (width, height)
}

impl<P: Pixel> Image<P> {
    /// Creates a new image with the given width and height, with all pixels being set
    /// intially to `fill`.
    ///
    /// Both the width and height must be non-zero, or else this will panic. You should validate
    /// the width and height before calling this function.
    ///
    /// # Panics
    /// * `width` or `height` is zero.
    /// * The image would have more than `u32::MAX` pixels.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// // 16x16 RGB image with all pixels set to white
    /// let image = Image::new(16, 16, Rgb::white());
    ///
    /// assert_eq!(image.width(), 16);
    /// assert_eq!(image.height(), 16);
    /// assert_eq!(image.pixel(0, 0), &Rgb::white());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn new(width: u32, height: u32, fill: P) -> Self {
        assert_nonzero!(width, height);
        let len = width
            .checked_mul(height)
            .expect("image dimensions are too large");

        Self {
            width: NonZeroU32::new(width).unwrap(),
            height: NonZeroU32::new(height).unwrap(),
            data: vec![fill; len as usize],
            format: ImageFormat::default(),
            overlay: OverlayMode::default(),
            palette: None,
        }
    }

    /// Creates an image from decoded data, which comes from untrusted input and so is validated
    /// here rather than asserted.
    #[allow(dead_code)] // only used by decoders, which are all behind cargo features
    pub(crate) fn from_decoded(
        width: u32,
        height: u32,
        data: Vec<P>,
        format: ImageFormat,
        palette: Option<Arc<[P::Color]>>,
    ) -> Result<Self> {
        let (Some(nz_width), Some(nz_height)) = (NonZeroU32::new(width), NonZeroU32::new(height))
        else {
            return Err(Error::DecodingError(format!(
                "image has invalid dimensions {width}x{height}"
            )));
        };
        if width.checked_mul(height).map(|len| len as usize) != Some(data.len()) {
            return Err(Error::IncompatibleImageData {
                width,
                height,
                received: data.len(),
            });
        }

        Ok(Self {
            width: nz_width,
            height: nz_height,
            data,
            format,
            overlay: OverlayMode::default(),
            palette,
        })
    }

    /// Creates a new image with the given width and height. The pixels are then resolved through
    /// then given callback function which takes two parameters (the x and y coordinates of each
    /// pixel) and returns a pixel.
    ///
    /// # Panics
    /// * The width or height is zero, or the image would have more than [`u32::MAX`] pixels.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let gradient = Image::from_fn(256, 256, |x, _y| Luma(x as u8));
    ///
    /// assert_eq!(gradient.pixel(0, 0), &Luma(0));
    /// assert_eq!(gradient.pixel(255, 0), &Luma(255));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn from_fn(width: u32, height: u32, f: impl Fn(u32, u32) -> P) -> Self {
        assert_nonzero!(width, height);
        let len = width
            .checked_mul(height)
            .expect("image dimensions are too large");

        let mut pixels = Vec::with_capacity(len as usize);
        for y in 0..height {
            extend_mapped(&mut pixels, 0..width, |x| f(x, y));
        }
        Self::from_pixels(width, pixels)
    }

    /// Creates a new image with the given width and height from the provided fill that implements
    /// [`IntoFill`]. This can be a solid color, gradient, or something else.
    ///
    /// # Example
    /// ```
    /// use ril::colors::*;
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let gradient = LinearGradient::from_iter([RED, ORANGE, YELLOW, GREEN, BLUE]);
    /// let image = Image::from_fill(256, 256, gradient);
    ///
    /// assert_eq!(image.pixel(0, 0), &RED);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn from_fill<F: IntoFill<Pixel = P>>(width: u32, height: u32, fill: F) -> Self {
        let fill = fill.into_fill().with_bounding_box((0, 0, width, height));
        Self::from_fn(width, height, |x, y| fill.get_pixel(x, y))
    }

    /// Creates a new image shaped with the given width and a 1-dimensional sequence of pixels
    /// which will be shaped according to the width.
    ///
    /// # Panics
    /// * `width` is zero.
    /// * `pixels` is empty, or has more than `u32::MAX` pixels.
    /// * The length of the pixels is not a multiple of the width.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::from_pixels(2, &[Luma(0), Luma(1), Luma(2), Luma(3)]);
    ///
    /// assert_eq!(image.width(), 2);
    /// assert_eq!(image.height(), 2);
    /// assert_eq!(image.pixel(1, 1), &Luma(3));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn from_pixels(width: u32, pixels: impl AsRef<[P]>) -> Self {
        assert_nonzero!(width);
        let pixels = pixels.as_ref();
        let (width, height) = shape_pixels(width, pixels.len());

        Self {
            width,
            height,
            data: pixels.to_vec(),
            format: ImageFormat::default(),
            overlay: OverlayMode::default(),
            palette: None,
        }
    }

    /// Creates a new image shaped with the given width and a 1-dimensional sequence of paletted
    /// pixels which will be shaped according to the width.
    ///
    /// # Panics
    /// * `width` is zero.
    /// * `pixels` is empty, or has more than `u32::MAX` pixels.
    /// * The length of the pixels is not a multiple of the width.
    /// * The palette is empty.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
    ///     2,
    ///     vec![Rgb::white(), Rgb::black()],
    ///     &[0, 1, 0, 1],
    /// );
    /// assert_eq!(image.color_at(1, 1), Rgb::black());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn from_paletted_pixels(
        width: u32,
        palette: impl Into<Vec<P::Color>>,
        pixels: impl AsRef<[P::Subpixel]>,
    ) -> Self
    where
        P: Paletted,
    {
        assert_nonzero!(width);

        let pixels = pixels.as_ref();
        let (width, height) = shape_pixels(width, pixels.len());
        let palette: Arc<[P::Color]> = palette.into().into();
        debug_assert!(!palette.is_empty(), "palette must not be empty");

        Self {
            width,
            height,
            data: pixels.iter().map(|&p| P::from_index(p)).collect(),
            format: ImageFormat::default(),
            overlay: OverlayMode::default(),
            palette: Some(palette),
        }
    }

    /// Decodes an image with the explicitly given image encoding from the raw byte stream.
    ///
    /// # Errors
    /// * `DecodingError`: The image could not be decoded, maybe it is corrupt.
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let file = std::fs::File::open("image.png")?;
    /// let image = Image::<Rgb>::from_read(ImageFormat::Png, file)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_read(format: ImageFormat, bytes: impl Read) -> Result<Self> {
        format.run_decoder(bytes)
    }

    /// Decodes an image from the given read stream of bytes, inferring its encoding.
    ///
    /// # Errors
    /// * `DecodingError`: The image could not be decoded, maybe it is corrupt.
    /// * `UnknownEncodingFormat`: Could not infer the encoding from the image. Try explicitly
    ///   specifying it.
    /// * `UnsupportedFormat`: No decoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let file = std::fs::File::open("image.png")?;
    /// let image = Image::<Rgb>::from_read_inferred(file)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_read_inferred(mut bytes: impl Read) -> Result<Self> {
        // A single `read` may return fewer bytes than requested, so read until the sample is full.
        let mut sample = Vec::with_capacity(12);
        bytes.by_ref().take(12).read_to_end(&mut sample)?;

        match ImageFormat::infer_encoding(&sample) {
            ImageFormat::Unknown => Err(Error::UnknownEncodingFormat),
            format => format.run_decoder(sample.as_slice().chain(bytes)),
        }
    }

    /// Decodes an image with the explicitly given image encoding from the given bytes.
    /// Could be useful in conjunction with the `include_bytes!` macro.
    ///
    /// Currently, this is not any different from [`from_read`][Self::from_read].
    ///
    /// # Errors
    /// * `DecodingError`: The image could not be decoded, maybe it is corrupt.
    /// * `UnsupportedFormat`: No decoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Examples
    /// ```no_run,ignore
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let bytes = include_bytes!("sample.png") as &[u8];
    /// let image = Image::<Rgb>::from_bytes(ImageFormat::Png, bytes)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_bytes(format: ImageFormat, bytes: impl AsRef<[u8]>) -> Result<Self> {
        format.run_decoder(bytes.as_ref())
    }

    /// Decodes an image from the given bytes, inferring its encoding.
    /// Could be useful in conjunction with the `include_bytes!` macro.
    ///
    /// This is more efficient than [`from_read_inferred`][Self::from_read_inferred].
    ///
    /// # Errors
    /// * `DecodingError`: The image could not be decoded, maybe it is corrupt.
    /// * `UnknownEncodingFormat`: Could not infer the encoding from the image. Try explicitly
    ///   specifying it.
    /// * `UnsupportedFormat`: No decoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Examples
    /// ```no_run,ignore
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let bytes = include_bytes!("sample.png") as &[u8];
    /// let image = Image::<Rgb>::from_bytes_inferred(bytes)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_bytes_inferred(bytes: impl AsRef<[u8]>) -> Result<Self> {
        match ImageFormat::infer_encoding(bytes.as_ref()) {
            ImageFormat::Unknown => Err(Error::UnknownEncodingFormat),
            format => format.run_decoder(bytes.as_ref()),
        }
    }

    /// Opens a file from the given path and decodes it into an image.
    ///
    /// The encoding of the image is automatically inferred. You can explicitly pass in an encoding
    /// by using the [`from_read`][Self::from_read] method.
    ///
    /// # Errors
    /// * `DecodingError`: The image could not be decoded, maybe it is corrupt.
    /// * `UnknownEncodingFormat`: Could not infer the encoding from the image. Try explicitly
    ///   specifying it.
    /// * `IoError`: The file could not be opened.
    /// * `UnsupportedFormat`: No decoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Rgb>::open("sample.png")?;
    /// println!("Image dimensions: {}x{}", image.width(), image.height());
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let buffer = &mut Vec::new();
        let mut file = File::open(path.as_ref())?;
        file.read_to_end(buffer)?;

        let format = match ImageFormat::from_path(path)? {
            ImageFormat::Unknown => match ImageFormat::infer_encoding(buffer) {
                ImageFormat::Unknown => return Err(Error::UnknownEncodingFormat),
                format => format,
            },
            format => format,
        };

        format.run_decoder(buffer.as_slice())
    }

    /// Encodes the image with the given encoding and writes it to the given write buffer.
    ///
    /// # Errors
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::new(100, 100, Rgb::new(255, 0, 0));
    /// let mut out = Vec::new();
    /// image.encode(ImageFormat::Png, &mut out)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn encode(&self, encoding: ImageFormat, dest: impl Write) -> Result<()> {
        encoding.run_encoder(self, dest)
    }

    /// Saves the image with the given encoding to the given path.
    /// You can try saving to a memory buffer by using the [`Self::encode`] method.
    ///
    /// # Errors
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::new(100, 100, Rgb::new(255, 0, 0));
    /// image.save(ImageFormat::Png, "out.png")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn save(&self, encoding: ImageFormat, path: impl AsRef<Path>) -> Result<()> {
        self.as_view().save(encoding, path)
    }

    /// Saves the image to the given path, inferring the encoding from the path/filename extension.
    ///
    /// This is obviously slower than [`Self::save`] since this method itself uses it. You should
    /// only use this method if the filename is dynamic, or if you do not know the desired encoding
    /// before runtime.
    ///
    /// # See Also
    /// * [`Self::save`] for more information on how saving works.
    ///
    /// # Errors
    /// * Could not infer encoding format.
    /// * An error occured during encoding.
    /// * `UnsupportedFormat`: No encoder is available for the format. Is its cargo feature
    ///   enabled?
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::new(100, 100, Rgb::new(255, 0, 0));
    /// image.save_inferred("out.png")?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn save_inferred(&self, path: impl AsRef<Path>) -> Result<()> {
        self.as_view().save_inferred(path)
    }

    #[inline]
    #[must_use]
    const fn resolve_coordinate(&self, x: u32, y: u32) -> usize {
        if x >= self.width() || y >= self.height() {
            usize::MAX
        } else {
            (y * self.width() + x) as usize
        }
    }

    /// Borrows the entire image as an [`ImageView`]. This is the equivalent of [`Vec::as_slice`].
    #[inline]
    #[must_use]
    pub fn as_view(&self) -> ImageView<'_, P> {
        ImageView::from_image(self)
    }

    /// Borrows the entire image as an [`ImageViewMut`]. This is the equivalent of
    /// [`Vec::as_mut_slice`].
    #[inline]
    #[must_use]
    pub fn as_view_mut(&mut self) -> ImageViewMut<'_, P> {
        ImageViewMut::from_image(self)
    }

    /// Returns a view of a part of this image, from `(x1, y1)` up to but not including `(x2, y2)`.
    /// The pixels are borrowed and not copied.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of the image.
    ///
    /// # See Also
    /// * [`Self::get_view`] for a version that does not panic
    /// * [`Self::crop`] for cropping the image itself
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// let image = Image::from_fn(8, 8, |x, y| Rgb::new(x as u8, y as u8, 0));
    /// let view = image.view(2, 3, 6, 8);
    ///
    /// assert_eq!(view.dimensions(), (4, 5));
    /// assert_eq!(view.pixel(0, 0), &Rgb::new(2, 3, 0));
    /// ```
    #[must_use]
    #[track_caller]
    pub fn view(&self, x1: u32, y1: u32, x2: u32, y2: u32) -> ImageView<'_, P> {
        self.as_view().view(x1, y1, x2, y2)
    }

    /// Returns a view of a part of this image, but only if it is not empty and entirely inside of
    /// the image. See [`Self::view`] for more information.
    #[must_use]
    pub fn get_view(&self, x1: u32, y1: u32, x2: u32, y2: u32) -> Option<ImageView<'_, P>> {
        self.as_view().get_view(x1, y1, x2, y2)
    }

    /// Returns a mutable view of a part of this image, from `(x1, y1)` up to but not including
    /// `(x2, y2)`. Any changes to the view are made to this image.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of the image.
    ///
    /// # See Also
    /// * [`Self::get_view_mut`] for a version that does not panic
    #[must_use]
    #[track_caller]
    pub fn view_mut(&mut self, x1: u32, y1: u32, x2: u32, y2: u32) -> ImageViewMut<'_, P> {
        let dimensions = self.dimensions();
        self.get_view_mut(x1, y1, x2, y2)
            .unwrap_or_else(|| crate::view::invalid_region(dimensions, (x1, y1, x2, y2)))
    }

    /// Returns a mutable view of a part of this image, but only if it is not empty and entirely
    /// inside of the image. See [`Self::view_mut`] for more information.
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

    /// Returns the width of the image.
    #[inline]
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width.get()
    }

    /// Returns the height of the image.
    #[inline]
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height.get()
    }

    /// Returns the nearest pixel coordinates to the center of the image.
    ///
    /// This uses integer division which means if an image dimension is not even, then the value is
    /// rounded down - e.g. a 5x5 image returns ``(2, 2)``, rounded down from ``(2.5, 2.5)``.
    #[inline]
    #[must_use]
    pub const fn center(&self) -> (u32, u32) {
        (self.width() / 2, self.height() / 2)
    }

    /// Returns an iterator of slices representing the pixels of the image.
    /// Each slice in the Vec is a row. The returned slice should be of ``Vec<&[P; width]>``.
    #[inline]
    pub fn pixels(&self) -> impl Iterator<Item = &[P]> {
        self.data.chunks_exact(self.width() as usize)
    }

    /// Returns the pixels of the image as one contiguous slice, in row-major order.
    ///
    /// The length of the slice is always `width * height`.
    #[inline]
    #[must_use]
    pub fn data(&self) -> &[P] {
        &self.data
    }

    /// Returns the pixels of the image as one contiguous mutable slice, in row-major order.
    ///
    /// Use [`Self::set_data`] to replace the pixels with a new buffer.
    #[inline]
    #[must_use]
    pub fn data_mut(&mut self) -> &mut [P] {
        &mut self.data
    }

    /// Consumes the image and returns its pixels, in row-major order.
    #[inline]
    #[must_use]
    pub fn into_data(self) -> Vec<P> {
        self.data
    }

    /// Returns the encoding format of the image. This is nothing more but metadata about the image.
    /// When saving the image, you will still have to explicitly specify the encoding format.
    #[inline]
    #[must_use]
    pub const fn format(&self) -> ImageFormat {
        self.format
    }

    /// Returns the overlay mode of the image.
    #[inline]
    #[must_use]
    pub const fn overlay_mode(&self) -> OverlayMode {
        self.overlay
    }

    /// Returns the same image with its overlay mode set to the given value.
    #[must_use]
    pub const fn with_overlay_mode(mut self, mode: OverlayMode) -> Self {
        self.overlay = mode;
        self
    }

    /// Returns the dimensions of the image.
    #[inline]
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width(), self.height())
    }

    /// Returns the amount of pixels in the image.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> u32 {
        self.width() * self.height()
    }

    /// Returns true if the image contains no pixels.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a reference of the pixel at the given coordinates.
    #[inline]
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> &P {
        &self.data[self.resolve_coordinate(x, y)]
    }

    /// Returns a reference of the pixel at the given coordinates, but only if it exists.
    #[inline]
    #[must_use]
    pub fn get_pixel(&self, x: u32, y: u32) -> Option<&P> {
        self.data.get(self.resolve_coordinate(x, y))
    }

    /// Returns a mutable reference to the pixel at the given coordinates.
    #[inline]
    pub fn pixel_mut(&mut self, x: u32, y: u32) -> &mut P {
        let pos = self.resolve_coordinate(x, y);

        &mut self.data[pos]
    }

    /// Sets the pixel at the given coordinates to the given pixel.
    #[inline]
    pub fn set_pixel(&mut self, x: u32, y: u32, pixel: P) {
        let pos = self.resolve_coordinate(x, y);

        self.data[pos] = pixel;
    }

    /// Overlays the pixel at the given coordinates with the given pixel according to the overlay
    /// mode.
    #[inline]
    pub fn overlay_pixel(&mut self, x: u32, y: u32, pixel: P) {
        self.overlay_pixel_with_mode(x, y, pixel, self.overlay);
    }

    /// Overlays the pixel at the given coordinates with the given pixel according to the specified
    /// overlay mode.
    ///
    /// If the pixel is out of bounds, nothing occurs: the method will fail silently.
    /// This is expected, use [`Self::set_pixel`] if you want this to panic, or to use a custom
    /// overlay mode use [`Self::pixel_mut`].
    #[inline]
    pub fn overlay_pixel_with_mode(&mut self, x: u32, y: u32, pixel: P, mode: OverlayMode) {
        let pos = self.resolve_coordinate(x, y);

        if let Some(target) = self.data.get_mut(pos) {
            *target = target.overlay(pixel, mode);
        }
    }

    /// Overlays the pixel at the given coordinates with the given alpha intensity. This does not
    /// regard the overlay mode, since this is usually used for anti-aliasing.
    ///
    /// If the pixel is out of bounds, nothing occurs: this method will fail silently.
    /// This is expected, use [`Self::set_pixel`] if you want this to panic, or to use a custom
    /// overlay mode use [`Self::pixel_mut`].
    #[inline]
    pub fn overlay_pixel_with_alpha(
        &mut self,
        x: u32,
        y: u32,
        pixel: P,
        mode: OverlayMode,
        alpha: u8,
    ) {
        let pos = self.resolve_coordinate(x, y);

        if let Some(target) = self.data.get_mut(pos) {
            *target = target.overlay_with_alpha(pixel, mode, alpha);
        }
    }

    /// Applies a color transformation across this image in place.
    ///
    /// For true-color images this maps every pixel. For paletted images this maps the palette and
    /// leaves the index buffer untouched, which is `O(palette)` rather than `O(width * height)`.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(2, 2, Rgb::white());
    /// image.map_colors(|color| !color);
    ///
    /// assert_eq!(image.pixel(0, 0), &Rgb::black());
    /// # Ok(())
    /// # }
    /// ```
    pub fn map_colors(&mut self, f: impl FnMut(P::Color) -> P::Color) {
        P::map_colors_in_place(self, f);
    }

    /// Inverts this image in place.
    ///
    /// For anything with alpha, alpha is not inverted.
    ///
    /// For paletted images this inverts the palette rather than the pixels, so it costs one
    /// operation per palette entry no matter how large the image is.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(1, 1, Rgb::black());
    /// image.invert();
    ///
    /// assert_eq!(image.pixel(0, 0), &Rgb::white());
    /// # Ok(())
    /// # }
    /// ```
    pub fn invert(&mut self)
    where
        P::Color: Not<Output = P::Color>,
    {
        self.map_colors(|color| !color);
    }

    /// Takes this image and inverts it. Useful for method chaining.
    ///
    /// This is the same as `!image`, which can be hard to read in longer method chains.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::new(4, 4, Rgb::black());
    /// let result = image.cropped(0, 0, 2, 2).inverted().darkened(55);
    ///
    /// assert_eq!(result.pixel(0, 0), &Rgb::new(200, 200, 200));
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn inverted(mut self) -> Self
    where
        P::Color: Not<Output = P::Color>,
    {
        self.invert();
        self
    }

    /// Brightens the image by increasing all pixels by the specified amount of subpixels in place.
    /// See [`Self::darken`] to darken the image, since this usually does not take any negative
    /// values.
    ///
    /// A subpixel is a value of a pixel's component, for example in RGB, each subpixel is a value
    /// of either R, G, or B.
    ///
    /// For anything with alpha, alpha is not brightened.
    ///
    /// For paletted images this brightens the palette rather than the pixels.
    pub fn brighten(&mut self, amount: <P::Color as Pixel>::Subpixel)
    where
        <P::Color as Pixel>::Subpixel: SaturatingAdd + Copy,
    {
        self.map_colors(|color| color.map_subpixels(|value| value.saturating_add(&amount), |a| a));
    }

    /// Darkens the image by decreasing all pixels by the specified amount of subpixels in place.
    /// See [`Self::brighten`] to brighten the image, since this usually does not take any negative
    /// values.
    ///
    /// A subpixel is a value of a pixel's component, for example in RGB, each subpixel is a value
    /// of either R, G, or B.
    ///
    /// For anything with alpha, alpha is not brightened.
    ///
    /// For paletted images this darkens the palette rather than the pixels.
    pub fn darken(&mut self, amount: <P::Color as Pixel>::Subpixel)
    where
        <P::Color as Pixel>::Subpixel: SaturatingSub + Copy,
    {
        self.map_colors(|color| color.map_subpixels(|value| value.saturating_sub(&amount), |a| a));
    }

    /// Takes this image and brightens it by increasing all pixels by the specified amount of
    /// subpixels. Negative values will darken the image. Useful for method chaining.
    ///
    /// See [`Self::darkened`] to darken the image, since this usually does not take any negative
    /// values.
    ///
    /// A subpixel is a value of a pixel's component, for example in RGB, each subpixel is a value.
    ///
    /// For anything with alpha, alpha is not brightened.
    #[must_use]
    pub fn brightened(mut self, amount: <P::Color as Pixel>::Subpixel) -> Self
    where
        <P::Color as Pixel>::Subpixel: SaturatingAdd + Copy,
    {
        self.brighten(amount);
        self
    }

    /// Takes this image and darkens it by decreasing all pixels by the specified amount of
    /// subpixels. Negative values will brighten the image. Useful for method chaining.
    ///
    /// See [`Self::brightened`] to brighten the image, since this usually does not take any
    /// negative values.
    ///
    /// A subpixel is a value of a pixel's component, for example in RGB, each subpixel is a value.
    ///
    /// For anything with alpha, alpha is not brightened.
    #[must_use]
    pub fn darkened(mut self, amount: <P::Color as Pixel>::Subpixel) -> Self
    where
        <P::Color as Pixel>::Subpixel: SaturatingSub + Copy,
    {
        self.darken(amount);
        self
    }

    #[allow(clippy::cast_lossless)]
    fn prepare_hue_matrix(degrees: i32) -> (f64, f64, f64, f64, f64, f64, f64, f64, f64) {
        let degrees = (degrees % 360) as f64;
        let radians = degrees.to_radians();
        let sinv = radians.sin();
        let cosv = radians.cos();

        (
            sinv.mul_add(-0.213, cosv.mul_add(0.787, 0.213)),
            sinv.mul_add(-0.715, cosv.mul_add(-0.715, 0.715)),
            sinv.mul_add(0.928, cosv.mul_add(-0.072, 0.072)),
            sinv.mul_add(0.143, cosv.mul_add(-0.213, 0.213)),
            sinv.mul_add(0.140, cosv.mul_add(0.285, 0.715)),
            sinv.mul_add(-0.283, cosv.mul_add(-0.072, 0.072)),
            sinv.mul_add(-0.787, cosv.mul_add(-0.213, 0.213)),
            sinv.mul_add(0.715, cosv.mul_add(-0.715, 0.715)),
            sinv.mul_add(0.072, cosv.mul_add(0.928, 0.072)),
        )
    }

    /// Hue rotates the image by the specified amount of degrees in place.
    ///
    /// The hue is a standard angle degree, that is a value between 0 and 360, although values
    /// below and above will be wrapped using the modulo operator.
    ///
    /// For anything with alpha, alpha is not rotated.
    ///
    /// For paletted images this rotates the palette rather than the pixels.
    pub fn hue_rotate(&mut self, degrees: i32)
    where
        P::Color: TrueColor,
    {
        let mat = Self::prepare_hue_matrix(degrees);

        self.map_colors(|color| {
            let (r, g, b, a) = color.as_rgba_tuple();
            let (r, g, b) = (f64::from(r), f64::from(g), f64::from(b));

            P::Color::from_rgba_tuple((
                mat.2.mul_add(b, mat.0.mul_add(r, mat.1 * g)) as u8,
                mat.5.mul_add(b, mat.3.mul_add(r, mat.4 * g)) as u8,
                mat.8.mul_add(b, mat.6.mul_add(r, mat.7 * g)) as u8,
                a,
            ))
        });
    }

    /// Takes this image and hue rotates it by the specified amount of degrees.
    /// Useful for method chaining.
    ///
    /// See [`Self::hue_rotate`] for more information.
    #[must_use]
    pub fn hue_rotated(mut self, degrees: i32) -> Self
    where
        P::Color: TrueColor,
    {
        self.hue_rotate(degrees);
        self
    }

    /// Returns the image replaced with the given data.
    ///
    /// The function should take the current image data and return the new data.
    ///
    /// # Panics
    /// * The returned data has a different length than the current data.
    ///
    /// # Note
    /// The output image has no palette, since `f` maps raw data and cannot say what the result
    /// indexes into. To go from a paletted image to a true-color one use
    /// [`Self::flatten_palette`]; to go the other way use [`Self::quantize`]. To edit a paletted
    /// image in color space and keep it paletted, use [`Self::edit_colors`].
    ///
    /// [`Self::edit_colors`]: Image::edit_colors
    pub fn map_data<T: Pixel>(self, f: impl FnOnce(Vec<P>) -> Vec<T>) -> Image<T> {
        let len = self.data.len();
        let data = f(self.data);
        assert_eq!(len, data.len(), "malformed data");

        Image {
            width: self.width,
            height: self.height,
            data,
            format: self.format,
            overlay: self.overlay,
            palette: None,
        }
    }

    /// Sets the data of this image to the new data. This is used a lot internally,
    /// but should rarely be used by you.
    ///
    /// # Panics
    /// * Panics if the data is malformed.
    pub fn set_data(&mut self, data: Vec<P>) {
        assert_eq!(self.data.len(), data.len(), "malformed data");

        self.data = data;
    }

    /// Returns the image with each pixel in the image mapped to the given function.
    ///
    /// The function should take the pixel and return another pixel.
    pub fn map_pixels<T: Pixel>(self, mut f: impl FnMut(P) -> T) -> Image<T> {
        self.map_data(|data| collect_mapped(data.iter(), |pixel| f(pixel.load())))
    }

    /// Returns the image with the each pixel in the image mapped to the given function, with
    /// the function taking additional data of the pixel.
    ///
    /// The function should take the x and y coordinates followed by the pixel and return the new
    /// pixel.
    pub fn map_pixels_with_coords<T: Pixel>(self, f: impl Fn(u32, u32, P) -> T) -> Image<T> {
        let width = self.width();

        self.map_data(|data| {
            let mut pixels = Vec::with_capacity(data.len());
            for (row, y) in data.chunks_exact(width as usize).zip(0..) {
                extend_mapped(&mut pixels, row.iter().enumerate(), |(x, pixel)| {
                    f(x as u32, y, pixel.load())
                });
            }
            pixels
        })
    }

    /// Similar to [`Self::map_pixels_with_coords`], but this maps the pixels in place.
    ///
    /// This means that the output pixel type must be the same.
    pub fn map_in_place(&mut self, f: impl Fn(u32, u32, &mut P)) {
        self.as_view_mut().map_in_place(f);
    }

    /// Returns the image with each row of pixels represented as a slice mapped to the given
    /// function.
    ///
    /// The function should take the y coordinate followed by the row of pixels
    /// (represented as a slice) and return an Iterator of pixels.
    pub fn map_rows<I, T: Pixel>(self, f: impl Fn(u32, &[P]) -> I) -> Image<T>
    where
        I: IntoIterator<Item = T>,
    {
        let width = self.width();

        self.map_data(|data| {
            data.chunks(width as usize)
                .zip(0..)
                .flat_map(|(row, y)| f(y, row))
                .collect()
        })
    }

    /// Iterates over each row of pixels in the image.
    pub fn rows(&self) -> impl Iterator<Item = &[P]> {
        self.data.chunks_exact(self.width() as usize)
    }

    /// Converts the image into an image with the given pixel type.
    ///
    /// # Note
    /// This maps pixels, so it cannot convert between paletted pixel types: mapping an index to
    /// another index would leave the palette behind. Use [`Self::map_palette`] to convert the
    /// palette's color type, or the `From`/`Into` impls, which do this for you.
    ///
    /// The `From`/`Into` impls work regardless of the pixel type.
    #[must_use]
    pub fn convert<T: Pixel + From<P>>(self) -> Image<T> {
        self.map_data(|data| convert_pixels(&data))
    }

    /// Sets the encoding format of this image. Note that when saving the file,
    /// an encoding format will still have to be explicitly specified.
    /// This is more or less image metadata.
    pub const fn set_format(&mut self, format: ImageFormat) {
        self.format = format;
    }

    /// Applies the given [`Filter`] to this image in place.
    ///
    /// # Panics
    /// * The filter does not preserve the dimensions of the image.
    ///
    /// # See Also
    /// * [`ImageViewMut::apply_filter`] for only filtering a part of an image
    pub fn apply_filter(&mut self, filter: &impl Filter<P, Output = P>) {
        self.data = self.as_view().filtered(filter).data;
    }

    /// Applies the given [`Filter`] to this image, returning a new image. See
    /// [`filter`][crate::filter] for all available filters.
    ///
    /// # Panics
    /// * The filter does not preserve the dimensions of the image.
    #[must_use]
    pub fn filtered<F: Filter<P>>(&self, filter: &F) -> Image<F::Output> {
        self.as_view().filtered(filter)
    }

    /// Crops this image in place to the given bounding box.
    ///
    /// # Panics
    /// * The width or height of the bounding box is less than 1.
    /// * The bounding box extends outside of the image.
    pub fn crop(&mut self, x1: u32, y1: u32, x2: u32, y2: u32) {
        assert!(
            x1 < x2 && y1 < y2,
            "width and height of the crop must be at least 1"
        );
        assert!(
            x2 <= self.width() && y2 <= self.height(),
            "crop ({x1}, {y1}, {x2}, {y2}) extends outside of the image with dimensions {:?}",
            self.dimensions(),
        );

        let old_width = self.width() as usize;
        let (width, height) = ((x2 - x1) as usize, (y2 - y1) as usize);

        // Rows only ever move towards the start, so this can be done in place
        for row in 0..height {
            let start = (y1 as usize + row) * old_width + x1 as usize;
            self.data.copy_within(start..start + width, row * width);
        }
        self.data.truncate(width * height);
        self.data.shrink_to_fit();

        self.width = NonZeroU32::new(x2 - x1).unwrap();
        self.height = NonZeroU32::new(y2 - y1).unwrap();
    }

    /// Takes this image and crops it to the given box. Useful for method chaining.
    #[must_use]
    pub fn cropped(mut self, x1: u32, y1: u32, x2: u32, y2: u32) -> Self {
        self.crop(x1, y1, x2, y2);
        self
    }

    /// Mirrors, or flips this image horizontally (about the y-axis) in place.
    pub fn mirror(&mut self) {
        self.as_view_mut().mirror();
    }

    /// Takes this image and flips it horizontally (about the y-axis). Useful for method chaining.
    #[must_use]
    pub fn mirrored(mut self) -> Self {
        self.mirror();
        self
    }

    /// Flips this image vertically (about the x-axis) in place.
    pub fn flip(&mut self) {
        self.as_view_mut().flip();
    }

    /// Takes this image and flips it vertically, or about the x-axis. Useful for method chaining.
    #[must_use]
    pub fn flipped(mut self) -> Self {
        self.flip();
        self
    }

    /// Moves every pixel to the index returned by `f`, which is given its coordinates, and swaps the
    /// width and height.
    fn transpose_with(&mut self, f: impl Fn(usize, usize) -> usize) {
        // Rows of the source are columns of the output. Working in small blocks keeps both of them
        // in the CPU cache.
        const BLOCK_SIZE: usize = 32;

        let (width, height) = (self.width() as usize, self.height() as usize);
        let mut out = vec![self.data[0]; self.data.len()];

        for (block_y, rows) in self.data.chunks(width * BLOCK_SIZE).enumerate() {
            for block_x in (0..width).step_by(BLOCK_SIZE) {
                let end = (block_x + BLOCK_SIZE).min(width);

                for (y, row) in rows.chunks_exact(width).enumerate() {
                    let y = block_y * BLOCK_SIZE + y;
                    for (x, &pixel) in (block_x..end).zip(&row[block_x..end]) {
                        out[f(x, y)] = pixel;
                    }
                }
            }
        }

        debug_assert_eq!(out.len(), width * height);
        self.data = out;
        std::mem::swap(&mut self.width, &mut self.height);
    }

    /// Rotates this image by 90 degrees clockwise, or 270 degrees counterclockwise, in place.
    ///
    /// # See Also
    /// - [`Self::rotate`] for a version that can take any arbitrary amount of degrees
    /// - [`Self::rotated`] for the above method which does operate in-place - useful for method
    ///   chaining
    pub fn rotate_90(&mut self) {
        let height = self.height() as usize;
        self.transpose_with(|x, y| x * height + (height - 1 - y));
    }

    /// Rotates this image by 180 degrees in place.
    ///
    /// # See Also
    /// - [`Self::rotate`] for a version that can take any arbitrary amount of degrees
    /// - [`Self::rotated`] for the above method which does operate in-place - useful for method
    ///   chaining
    pub fn rotate_180(&mut self) {
        self.data.reverse();
    }

    /// Rotates this image by 270 degrees clockwise, or 90 degrees counterclockwise, in place.
    ///
    /// # See Also
    /// - [`Self::rotate`] for a version that can take any arbitrary amount of degrees
    /// - [`Self::rotated`] for the above method which does operate in-place - useful for method
    ///   chaining
    pub fn rotate_270(&mut self) {
        let (width, height) = (self.width() as usize, self.height() as usize);
        self.transpose_with(|x, y| (width - 1 - x) * height + y);
    }

    /// Rotates this image in place about its center. There are optimized rotating algorithms for
    /// 90, 180, and 270 degree rotations (clockwise).
    ///
    /// As mentioned, the argument is specified in degrees.
    ///
    /// # See Also
    /// - [`Self::rotated`] for this method which does operate in-place - useful for method chaining
    pub fn rotate(&mut self, mut degrees: i32) {
        degrees %= 360;

        match degrees {
            0 => (),
            90 => self.rotate_90(),
            180 => self.rotate_180(),
            270 => self.rotate_270(),
            _ => unimplemented!(
                "currently only rotations of 0, 90, 180, and 270 degrees are supported",
            ),
        }
    }

    /// Takes the image and rotates it by the specified amount of degrees about its center. Useful
    /// for method chaining. There are optimized rotating algorithms for 90, 180, and 270 degree
    /// rotations.
    #[must_use]
    pub fn rotated(mut self, degrees: i32) -> Self {
        self.rotate(degrees);
        self
    }

    /// Resizes this image in place to the given dimensions using the given resizing algorithm
    /// in place.
    ///
    /// `width` and `height` must be greater than 0, otherwise this method will panic. You should
    /// validate user input before calling this method.
    ///
    /// Paletted images are resized in color space, and each resulting color is then replaced with the
    /// closest one in the palette. The palette itself does not change.
    ///
    /// # Panics
    /// * `width` or `height` is zero.
    /// * The image would have more than `u32::MAX` pixels.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(256, 256, Rgb::white());
    /// assert_eq!(image.dimensions(), (256, 256));
    ///
    /// image.resize(64, 64, ResizeAlgorithm::Lanczos3);
    /// assert_eq!(image.dimensions(), (64, 64));
    /// # Ok(())
    /// # }
    /// ```
    #[cfg(feature = "resize")]
    pub fn resize(&mut self, width: u32, height: u32, algorithm: ResizeAlgorithm) {
        assert_nonzero!(width, height);

        let width = NonZeroU32::new(width).unwrap();
        let height = NonZeroU32::new(height).unwrap();

        self.data = crate::resize::resize(
            &self.data,
            self.palette.as_deref(),
            self.dimensions(),
            (width.get(), height.get()),
            algorithm,
        );
        self.width = width;
        self.height = height;
    }

    /// Takes this image and resizes this image to the given dimensions using the given
    /// resizing algorithm. Useful for method chaining.
    ///
    /// `width` and `height` must be greater than 0, otherwise this method will panic. You should
    /// validate user input before calling this method.
    ///
    /// # Panics
    /// * `width` or `height` is zero.
    ///
    /// # See Also
    /// * [`Self::resize`] for a version that operates in-place
    #[must_use]
    #[cfg(feature = "resize")]
    pub fn resized(mut self, width: u32, height: u32, algorithm: ResizeAlgorithm) -> Self {
        self.resize(width, height, algorithm);
        self
    }

    /// Draws an object or shape onto this image.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(256, 256, Rgb::white());
    /// let rectangle = Rectangle::at(64, 64)
    ///     .with_size(128, 128)
    ///     .with_fill(Rgb::black());
    ///
    /// image.draw(&rectangle);
    /// # Ok(())
    /// # }
    /// ```
    pub fn draw(&mut self, entity: &(impl Draw<P> + ?Sized)) {
        entity.draw(&mut self.as_view_mut());
    }

    /// Takes this image, draws the given object or shape onto it, and returns it.
    /// Useful for method chaining and drawing multiple objects at once.
    ///
    /// # See Also
    /// * [`Self::draw`] for a version that operates in-place
    #[must_use]
    pub fn with(mut self, entity: &(impl Draw<P> + ?Sized)) -> Self {
        self.draw(entity);
        self
    }

    /// Pastes the given image, or a view of one, onto this image at the given x and y coordinates.
    /// This is a shorthand for using the [`Self::draw`] method with [`crate::Paste`].
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(256, 256, Rgb::white());
    /// let overlay_image = Image::open("overlay.png")?;
    ///
    /// image.paste(64, 64, &overlay_image);
    /// # Ok(())
    /// # }
    /// ```
    pub fn paste<'a>(&mut self, x: u32, y: u32, image: impl Into<ImageView<'a, P>>)
    where
        P: 'a,
    {
        self.as_view_mut().paste(x, y, image);
    }

    /// Pastes the given image onto this image at the given x and y coordinates,
    /// masked with the given masking image.
    ///
    /// Currently, only [`BitPixel`] images are supported for the masking image.
    ///
    /// This is a shorthand for using the [`Self::draw`] method with [`crate::Paste`].
    ///
    /// # Example
    /// ```no_run
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::new(256, 256, Rgb::white());
    /// let overlay_image = Image::open("overlay.png")?;
    ///
    /// let (w, h) = overlay_image.dimensions();
    /// let mut mask = Image::new(w, h, BitPixel::off());
    /// mask.draw(&Ellipse::from_bounding_box(0, 0, w, h).with_fill(BitPixel::on()));
    ///
    /// image.paste_with_mask(64, 64, &overlay_image, &mask);
    /// # Ok(())
    /// # }
    /// ```
    pub fn paste_with_mask<'a, 'b>(
        &mut self,
        x: u32,
        y: u32,
        image: impl Into<ImageView<'a, P>>,
        mask: impl Into<ImageView<'b, BitPixel>>,
    ) where
        P: 'a,
    {
        self.as_view_mut().paste_with_mask(x, y, image, mask);
    }

    /// Masks the alpha values of this image with the luminance values of the given single-channel
    /// [`Luma`] image.
    ///
    /// If you want to mask using the alpha values of the image instead of providing an [`Luma`] image,
    /// you can split the bands of the image and extract the alpha band.
    ///
    /// This masking image must have the same dimensions as this image. If it doesn't, you will
    /// receive a panic.
    ///
    /// # Panics
    /// * The masking image has different dimensions from this image.
    pub fn mask_alpha<'a>(&mut self, mask: impl Into<ImageView<'a, Luma>>)
    where
        P: Alpha,
    {
        self.as_view_mut().mask_alpha(mask);
    }

    /// Returns the palette associated with this image as a slice.
    /// If there is no palette, this returns `None`.
    #[must_use]
    pub fn palette(&self) -> Option<&[P::Color]> {
        self.palette.as_deref()
    }

    /// Returns the palette associated with this image as a mutable slice.
    /// If there is no palette, this returns `None`.
    ///
    /// Palettes are reference-counted and shared between clones, so the first call to this after
    /// cloning an image copies the palette in order to leave the other clones alone. Cloning an
    /// image and only reading its palette never copies it.
    #[must_use]
    pub fn palette_mut(&mut self) -> Option<&mut [P::Color]> {
        self.palette.as_mut().map(Arc::make_mut)
    }

    /// Returns the reference-counted palette associated with this image, if any.
    ///
    /// Use this to share one palette between many images — a global color table across every frame
    /// of an animation, for instance — without copying it per frame.
    #[must_use]
    pub const fn palette_arc(&self) -> Option<&Arc<[P::Color]>> {
        self.palette.as_ref()
    }

    /// Sets the palette associated with this image, replacing any palette it already had.
    ///
    /// Passing an [`Arc`] cloned from another image's [`Self::palette_arc`] shares the palette
    /// between the two rather than duplicating it.
    pub fn set_palette(&mut self, palette: impl Into<Arc<[P::Color]>>) {
        self.palette = Some(palette.into());
    }

    /// Returns whether this image and `other` share the very same palette allocation.
    ///
    /// This is a pointer comparison, so it is `O(1)` and says nothing about images that merely
    /// happen to hold equal palettes. Encoders use it to skip requantizing frames.
    #[must_use]
    pub fn shares_palette_with(&self, other: &Self) -> bool {
        match (&self.palette, &other.palette) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Returns the palette associated with this image as a slice. You must uphold the guarantee
    /// that the image is paletted, otherwise this will result in undefined behaviour.
    ///
    /// # Safety
    /// * The image must always be paletted.
    ///
    /// # See Also
    /// * [`Self::palette`] - A safe, checked alternative to this method.
    #[must_use]
    pub unsafe fn palette_unchecked(&self) -> &[P::Color] {
        self.palette.as_ref().unwrap_unchecked()
    }

    /// Returns the palette associated with this image as a mutable slice. You must uphold the
    /// guarantee that the image is paletted, otherwise this will result in undefined behaviour.
    ///
    /// # Safety
    /// * The image must always be paletted.
    ///
    /// # See Also
    /// * [`Self::palette_mut`] - A safe, checked alternative to this method.
    #[must_use]
    pub unsafe fn palette_mut_unchecked(&mut self) -> &mut [P::Color] {
        Arc::make_mut(self.palette.as_mut().unwrap_unchecked())
    }

    /// Maps the palette of this image using the given function. If this image has no palette,
    /// this will do nothing.
    pub fn map_palette<U, F, C: TrueColor>(self, mut f: F) -> Image<U>
    where
        P: Paletted,
        U: Paletted + Pixel<Subpixel = P::Subpixel, Color = C>,
        F: FnMut(P::Color) -> C,
    {
        let palette = self
            .palette
            .map(|palette| palette.iter().map(|p| f(*p)).collect::<Arc<[_]>>());

        Image {
            width: self.width,
            height: self.height,
            data: self
                .data
                .into_iter()
                .map(|p| U::from_index(p.palette_index()))
                .collect(),
            format: self.format,
            overlay: self.overlay,
            palette,
        }
    }

    /// Takes this image and flattens this paletted image into an unpaletted image. This is similar
    /// to [`Self::convert`] but the output type is automatically resolved.
    ///
    /// # Panics
    /// * The image does not have a palette.
    /// * A pixel refers to a color that is not in the palette.
    #[must_use = "the image is consumed by this method and returns a new image"]
    pub fn flatten_palette(mut self) -> Image<P::Color>
    where
        P: Paletted,
    {
        let palette = self
            .palette
            .take()
            .expect("paletted image must have a palette");
        self.map_data(|data| {
            data.into_iter()
                .map(|pixel| pixel.color(&palette))
                .collect()
        })
    }

    /// Quantizes this image using its colors and turns it into its paletted counterpart.
    /// This currently only works with 8-bit palettes.
    ///
    /// This is similar to [`Self::convert`] but the output type is automatically resolved.
    /// This is also the inverse conversion of [`Self::flatten_palette`].
    ///
    /// # Errors
    /// * The palette could not be created.
    ///
    /// # Panics
    /// * Unable to quantize the image.
    ///
    /// # See Also
    /// * [`Quantizer`][crate::Quantizer] - Implementation of the core quantizer. Use this for more fine-grained
    ///   control over the quantization process, such as adjusting the quantization speed.
    #[must_use = "the image is consumed by this method and returns a new image"]
    pub fn quantize<T>(self, palette_size: u8) -> Image<T>
    where
        P: TrueColor,
        T: Pixel<Color = P> + Paletted<Subpixel = u8>,
    {
        let width = self.width();
        let (palette, pixels) = crate::quantize::Quantizer::new()
            .with_palette_size(palette_size as usize)
            .quantize(self.data)
            .expect("unable to quantize image");

        let mut image = Image::from_paletted_pixels(width, palette, pixels);
        image.truncate_palette();
        image
    }

    /// Drops palette entries past the highest index the image actually references.
    ///
    /// Quantizers routinely hand back a full 256-color table even when an image only uses a
    /// fraction of it, and encoders write out whatever they are given. Truncating first means a
    /// smaller color table on disk. Indices are untouched, so this never changes how the image
    /// looks.
    ///
    /// This only drops a trailing run of unused entries. See [`Self::shrink_palette`] to also
    /// reclaim gaps in the middle, at the cost of rewriting the index buffer.
    pub fn truncate_palette(&mut self)
    where
        P: Paletted,
    {
        let Some(palette) = self.palette.as_ref() else {
            return;
        };

        let extent = self
            .data
            .iter()
            .map(|p| p.palette_index().into())
            .max()
            .map_or(0, |max: usize| max + 1);

        if extent < palette.len() {
            self.palette = Some(palette[..extent].iter().copied().collect());
        }
    }
}

impl<C: TrueColor> Image<Paletted8<C>> {
    /// Returns the palette, or an empty slice if this image somehow has none.
    fn colors(&self) -> &[C] {
        self.palette.as_deref().unwrap_or_default()
    }

    /// Resolves and returns the color at the given coordinates.
    ///
    /// # Panics
    /// * The coordinates are out of bounds.
    /// * The pixel holds an index that is not in the palette.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
    ///     2,
    ///     vec![Rgb::white(), Rgb::black()],
    ///     &[0, 1, 1, 0],
    /// );
    ///
    /// assert_eq!(image.color_at(1, 0), Rgb::black());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn color_at(&self, x: u32, y: u32) -> C {
        self.get_color(x, y).expect("invalid palette index")
    }

    /// Resolves the color at the given coordinates, returning `None` if the coordinates are out of
    /// bounds or the pixel holds an index that is not in the palette.
    #[must_use]
    pub fn get_color(&self, x: u32, y: u32) -> Option<C> {
        let index = self.data.get(self.resolve_coordinate(x, y))?.index();
        self.colors().get(index as usize).copied()
    }

    /// Returns a [`Resolved`] view of the pixel at the given coordinates, pairing its index with
    /// this image's palette.
    ///
    /// # Panics
    /// * The coordinates are out of bounds.
    #[must_use]
    pub fn resolved(&self, x: u32, y: u32) -> Resolved<'_, C> {
        Resolved::new(self.pixel(x, y).index(), self.colors())
    }

    /// Iterates over every pixel as a [`Resolved`] view, in row-major order.
    ///
    /// The views borrow the palette rather than copying it, so this stays at one byte of stored
    /// state per pixel.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
    ///     2,
    ///     vec![Rgb::white(), Rgb::black()],
    ///     &[0, 1, 1, 0],
    /// );
    ///
    /// let black = image.resolved_pixels().filter(|p| p.color() == Rgb::black()).count();
    /// assert_eq!(black, 2);
    /// # Ok(())
    /// # }
    /// ```
    pub fn resolved_pixels(&self) -> impl Iterator<Item = Resolved<'_, C>> + '_ {
        let palette = self.colors();
        self.data
            .iter()
            .map(move |pixel| Resolved::new(pixel.index(), palette))
    }

    /// Iterates over the resolved color of every pixel, in row-major order.
    ///
    /// # Panics
    /// * A pixel holds an index that is not in the palette.
    pub fn resolved_colors(&self) -> impl Iterator<Item = C> + '_ {
        self.resolved_pixels().map(|resolved| resolved.color())
    }

    /// Builds a reverse lookup from colors back to indices in this image's palette.
    ///
    /// Build this once per operation and reuse it, rather than rescanning the palette per pixel.
    #[must_use]
    pub fn palette_map(&self) -> PaletteMap<C> {
        PaletteMap::new(self.colors())
    }

    /// Returns a true-color copy of this image with the palette resolved away.
    ///
    /// This is the borrowing counterpart of [`Self::flatten_palette`].
    ///
    /// # Panics
    /// * A pixel holds an index that is not in the palette.
    #[must_use]
    pub fn to_true_color(&self) -> Image<C> {
        let palette = self.colors();

        Image {
            width: self.width,
            height: self.height,
            data: self.data.iter().map(|p| p.color(palette)).collect(),
            format: self.format,
            overlay: self.overlay,
            palette: None,
        }
    }

    /// Sets the pixel at the given coordinates to the given color, resolving it to a palette index
    /// according to `resolver`.
    ///
    /// This builds a lookup map per call, so prefer [`Self::edit_colors`] when setting many pixels.
    ///
    /// # Errors
    /// * [`Error::ColorNotInPalette`]: `resolver` is [`PaletteResolver::Strict`] and the color is
    ///   not already in the palette.
    pub fn set_color(&mut self, x: u32, y: u32, color: C, resolver: PaletteResolver) -> Result<()> {
        let mut map = self.palette_map();
        let index = map.resolve(color, resolver)?;

        if map.has_grown() {
            self.palette = Some(map.into_palette().into());
        }
        let position = self.resolve_coordinate(x, y);
        if let Some(pixel) = self.data.get_mut(position) {
            *pixel = Paletted8::new(index);
        }
        Ok(())
    }

    /// Runs `f` against a true-color view of this image, then maps the result back onto the
    /// palette according to `resolver`.
    ///
    /// This is how operations that can introduce colors — drawing, compositing, blurring, resizing
    /// — are applied to a paletted image. They cannot work on indices directly, since interpolating
    /// or blending two indices is meaningless, so the image is resolved to true color, edited, and
    /// requantized against the palette with an explicit policy rather than a panic.
    ///
    /// `f` may change the image's dimensions; this image is resized to match.
    ///
    /// # Errors
    /// * [`Error::ColorNotInPalette`]: `resolver` is [`PaletteResolver::Strict`] and `f` produced a
    ///   color that is not in the palette. This image is left unchanged.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
    ///     4,
    ///     vec![Rgb::white(), Rgb::black()],
    ///     &[0; 16],
    /// );
    ///
    /// image.edit_colors(PaletteResolver::Nearest, |image| {
    ///     image.draw(&Rectangle::at(1, 1).with_size(2, 2).with_fill(Rgb::black()));
    /// })?;
    ///
    /// assert_eq!(image.color_at(1, 1), Rgb::black());
    /// assert_eq!(image.color_at(0, 0), Rgb::white());
    /// # Ok(())
    /// # }
    /// ```
    pub fn edit_colors(
        &mut self,
        resolver: PaletteResolver,
        f: impl FnOnce(&mut Image<C>),
    ) -> Result<()> {
        let mut flattened = self.to_true_color();
        f(&mut flattened);

        let mut map = self.palette_map();
        let data = flattened
            .data
            .iter()
            .map(|&color| map.resolve(color, resolver).map(Paletted8::new))
            .collect::<Result<Vec<_>>>()?;

        self.width = flattened.width;
        self.height = flattened.height;
        self.data = data;
        if map.has_grown() {
            self.palette = Some(map.into_palette().into());
        }
        Ok(())
    }

    /// Draws an entity onto this image in color space, resolving the result back to palette indices
    /// according to `resolver`.
    ///
    /// Shorthand for [`Self::edit_colors`] with a single [`Image::draw`] call.
    ///
    /// # Errors
    /// * [`Error::ColorNotInPalette`]: `resolver` is [`PaletteResolver::Strict`] and drawing
    ///   produced a color that is not in the palette.
    pub fn draw_colors(
        &mut self,
        resolver: PaletteResolver,
        entity: &(impl Draw<C> + ?Sized),
    ) -> Result<()> {
        self.edit_colors(resolver, |image| image.draw(entity))
    }

    /// Returns how many distinct palette entries this image actually references.
    ///
    /// This counts entries, not colors: a palette holding the same color twice counts it twice if
    /// both indices are used.
    #[must_use]
    pub fn used_colors(&self) -> usize {
        let mut seen = [false; crate::palette::MAX_PALETTE_LEN];
        for pixel in &self.data {
            seen[pixel.index() as usize] = true;
        }
        seen.iter().filter(|&&used| used).count()
    }

    /// Drops every palette entry this image does not reference and rewrites the indices to match.
    ///
    /// Unlike [`Self::truncate_palette`] this also reclaims unused entries in the middle of the
    /// palette, so it has to rewrite the index buffer. It never changes how the image looks.
    ///
    /// # Example
    /// ```
    /// # use ril::prelude::*;
    /// # fn main() -> ril::Result<()> {
    /// let mut image = Image::<Paletted8<Rgb>>::from_paletted_pixels(
    ///     2,
    ///     vec![Rgb::white(), Rgb::new(1, 2, 3), Rgb::black()],
    ///     &[0, 2, 2, 0],
    /// );
    /// image.shrink_palette();
    ///
    /// assert_eq!(image.palette().unwrap(), &[Rgb::white(), Rgb::black()]);
    /// assert_eq!(image.color_at(1, 0), Rgb::black());
    /// # Ok(())
    /// # }
    /// ```
    pub fn shrink_palette(&mut self) {
        let Some(palette) = self.palette.as_deref() else {
            return;
        };

        let mut used = vec![false; palette.len()];
        for pixel in &self.data {
            if let Some(slot) = used.get_mut(pixel.index() as usize) {
                *slot = true;
            }
        }
        if used.iter().all(|&used| used) {
            return;
        }

        let mut remap = vec![0_u8; palette.len()];
        let mut compacted = Vec::with_capacity(palette.len());
        for (old, _) in used.iter().enumerate().filter(|(_, &used)| used) {
            remap[old] = compacted.len() as u8;
            compacted.push(palette[old]);
        }

        for pixel in &mut self.data {
            *pixel = Paletted8::new(remap.get(pixel.index() as usize).copied().unwrap_or(0));
        }
        self.palette = Some(compacted.into());
    }
}

impl Image<Rgba> {
    /// Splits this image into an `Rgb` image and an `Luma` image, where the `Rgb` image contains the
    /// red, green, and blue color channels and the `Luma` image contains the alpha channel.
    ///
    /// There is a more optimized method available, [`Self::map_rgb_pixels`], if you only need to perform
    /// operations on individual RGB pixels. If you can, you should use that instead.
    ///
    /// # Example
    /// Rotating the image by 90 degrees but keeping the alpha channel untouched:
    ///
    /// ```no_run
    /// use ril::prelude::*;
    ///
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Rgba>::open("image.png")?;
    /// let (rgb, alpha) = image.split_rgb_and_alpha();
    /// let inverted = Image::from_rgb_and_alpha(rgb.rotated(90), alpha);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # See Also
    /// * [`Self::from_rgb_and_alpha`] - The inverse of this method.
    /// * [`Self::map_rgb_pixels`] - A more optimized method for performing operations on individual RGB
    ///   pixels.
    #[must_use]
    pub fn split_rgb_and_alpha(self) -> (Image<Rgb>, Image<Luma>) {
        let (r, g, b, a) = self.bands();
        (Image::from_bands((r, g, b)), a)
    }

    /// Creates an `Rgba` image from an `Rgb` image and an `Luma` image, where the `Rgb` image contains
    /// the red, green, and blue color channels and the `Luma` image contains the alpha channel.
    ///
    /// # Panics
    /// * The dimensions of the two images do not match.
    ///
    /// # See Also
    /// * [`Self::split_rgb_and_alpha`] - The inverse of this method.
    #[must_use]
    pub fn from_rgb_and_alpha(rgb: Image<Rgb>, alpha: Image<Luma>) -> Self {
        debug_assert_eq!(
            rgb.dimensions(),
            alpha.dimensions(),
            "dimensions of RGB and alpha images do not match",
        );
        rgb.map_data(|data| {
            data.into_iter()
                .zip(alpha.data)
                .map(|(Rgb { r, g, b }, Luma(a))| Rgba { r, g, b, a })
                .collect()
        })
    }

    /// Performs the given operation `f` on every pixel in this image, ignoring the alpha channel.
    /// The alpha channel is left untouched.
    ///
    /// # Example
    /// Inverting the image but keeping the alpha channel untouched:
    ///
    /// ```no_run
    /// use ril::prelude::*;
    ///
    /// # fn main() -> ril::Result<()> {
    /// let image = Image::<Rgba>::open("image.png")?;
    /// let inverted = image.map_rgb_pixels(|rgb| !rgb);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # See Also
    /// * [`Self::map_alpha_pixels`] - Performs the given operation on every pixel in the alpha
    ///   channel.
    /// * [`Self::split_rgb_and_alpha`] - If you need to operate on the entire `Image<Rgb>`
    ///   (and `Image<Luma>`).
    #[must_use]
    pub fn map_rgb_pixels(self, mut f: impl FnMut(Rgb) -> Rgb) -> Self {
        self.map_pixels(|Rgba { r, g, b, a }| {
            let Rgb { r, g, b } = f(Rgb { r, g, b });
            Rgba { r, g, b, a }
        })
    }

    /// Performs the given operation `f` on every pixel in the alpha channel of this image.
    /// The RGB channels are left untouched.
    ///
    /// # See Also
    /// * [`Self::map_rgb_pixels`] - Performs the given operation on every pixel in the RGB channels.
    /// * [`Self::split_rgb_and_alpha`] - If you need to operate on the entire `Image<Luma>`
    ///   (and `Image<Rgb>`).
    #[must_use]
    pub fn map_alpha_pixels(self, mut f: impl FnMut(Luma) -> Luma) -> Self {
        self.map_pixels(|Rgba { r, g, b, a }| Rgba {
            r,
            g,
            b,
            a: f(Luma(a)).value(),
        })
    }
}

impl From<Image<Paletted8<Rgb>>> for Image<Paletted8<Rgba>> {
    fn from(image: Image<Paletted8<Rgb>>) -> Self {
        image.map_palette(Into::into)
    }
}

impl From<Image<Paletted8<Rgba>>> for Image<Paletted8<Rgb>> {
    fn from(image: Image<Paletted8<Rgba>>) -> Self {
        image.map_palette(Into::into)
    }
}

macro_rules! impl_cast_quantize {
    ($t:ty: $p:ty) => {
        impl From<Image<$t>> for Image<$p> {
            fn from(image: Image<$t>) -> Self {
                let width = image.width();
                let (palette, pixels) = crate::quantize::Quantizer::new()
                    .quantize(image.data)
                    .expect("unable to quantize image");

                Image::from_paletted_pixels(width, palette, pixels)
            }
        }
    };
}

impl_cast_quantize!(Rgb: Paletted8<Rgb>);
impl_cast_quantize!(Rgba: Paletted8<Rgba>);

macro_rules! impl_cast {
    ($t:ty: $($f:ty)+) => {
        $(
            impl From<Image<$f>> for Image<$t> {
                fn from(f: Image<$f>) -> Self {
                    f.map_pixels(<$t>::from)
                }
            }
        )+
    };
}

impl_cast!(BitPixel: Luma Rgb Rgba Dynamic);
impl_cast!(Luma: BitPixel Rgb Rgba Dynamic);
impl_cast!(Rgb: BitPixel Luma Rgba Dynamic);
impl_cast!(Rgba: BitPixel Luma Rgb Dynamic);
impl_cast!(Dynamic: BitPixel Luma Rgb Rgba);

macro_rules! impl_cast_from_paletted {
    ($($t:ty),+) => {
        $(
            impl From<Image<Paletted8<Rgb>>> for Image<$t> {
                fn from(image: Image<Paletted8<Rgb>>) -> Self {
                    Image::<Rgb>::from(image).map_pixels(<$t>::from)
                }
            }
            impl From<Image<Paletted8<Rgba>>> for Image<$t> {
                fn from(image: Image<Paletted8<Rgba>>) -> Self {
                    Image::<Rgba>::from(image).map_pixels(<$t>::from)
                }
            }
        )+
    };
}

impl From<Image<Paletted8<Rgb>>> for Image<Rgb> {
    fn from(image: Image<Paletted8<Rgb>>) -> Self {
        image.flatten_palette()
    }
}

impl From<Image<Paletted8<Rgba>>> for Image<Rgba> {
    fn from(image: Image<Paletted8<Rgba>>) -> Self {
        image.flatten_palette()
    }
}

impl From<Image<Paletted8<Rgb>>> for Image<Rgba> {
    fn from(image: Image<Paletted8<Rgb>>) -> Self {
        image.flatten_palette().map_pixels(Rgba::from)
    }
}

impl From<Image<Paletted8<Rgba>>> for Image<Rgb> {
    fn from(image: Image<Paletted8<Rgba>>) -> Self {
        image.flatten_palette().map_pixels(Rgb::from)
    }
}

impl_cast_from_paletted!(BitPixel, Luma, Dynamic);

/// Represents an image with multiple channels, called bands.
///
/// Each band should be represented as a separate [`Image`] with [`Luma`] or [`BitPixel`] pixels.
pub trait Banded<T> {
    /// Takes this image and returns its bands.
    fn bands(&self) -> T;

    /// Creates a new image from the given bands.
    fn from_bands(bands: T) -> Self;
}

type Band = Image<Luma>;

macro_rules! map_idx {
    ($image:expr, $idx:expr) => {{
        use $crate::{Image, Luma};

        Image {
            width: $image.width,
            height: $image.height,
            data: $image
                .data
                .iter()
                .map(|p| Luma(p.as_bytes()[$idx]))
                .collect(),
            format: $image.format,
            overlay: $image.overlay,
            palette: None,
        }
    }};
}

macro_rules! extract_bands {
    ($image:expr; $($idx:literal)+) => {{
        ($(map_idx!($image, $idx)),+)
    }};
}

macro_rules! validate_dimensions {
    ($target:ident, $($others:ident),+) => {{
        $(
            assert_eq!(
                $target.dimensions(),
                $others.dimensions(),
                "bands have different dimensions: {} has dimensions of {:?}, which is different \
                from {} which has dimenesions of {:?}",
                stringify!($target),
                $target.dimensions(),
                stringify!($others),
                $others.dimensions()
            );
        )+
    }};
}

impl Banded<(Band, Band, Band)> for Image<Rgb> {
    fn bands(&self) -> (Band, Band, Band) {
        extract_bands!(self; 0 1 2)
    }

    fn from_bands((r, g, b): (Band, Band, Band)) -> Self {
        validate_dimensions!(r, g, b);

        r.map_data(|data| {
            data.into_iter()
                .zip(g.data)
                .zip(b.data)
                .map(|((Luma(r), Luma(g)), Luma(b))| Rgb::new(r, g, b))
                .collect()
        })
    }
}

impl Banded<(Band, Band, Band, Band)> for Image<Rgba> {
    fn bands(&self) -> (Band, Band, Band, Band) {
        extract_bands!(self; 0 1 2 3)
    }

    fn from_bands((r, g, b, a): (Band, Band, Band, Band)) -> Self {
        validate_dimensions!(r, g, b, a);

        r.map_data(|data| {
            data.into_iter()
                .zip(g.data)
                .zip(b.data)
                .zip(a.data)
                .map(|(((Luma(r), Luma(g)), Luma(b)), Luma(a))| Rgba::new(r, g, b, a))
                .collect()
        })
    }
}

impl<P: Pixel> Not for Image<P>
where
    P::Color: Not<Output = P::Color>,
{
    type Output = Self;

    fn not(mut self) -> Self::Output {
        self.invert();
        self
    }
}
