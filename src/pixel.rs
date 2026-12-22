//! Encloses pixel-related traits and pixel type implementations.

use crate::{
    encodings::ColorType,
    image::OverlayMode,
    palette::Resolved,
    Error::{DecodingError, InvalidHexCode, InvalidPaletteIndex, UnsupportedColorType},
    Image, Result,
};
use std::{
    borrow::Cow,
    fmt::{self, Debug, Formatter},
    hash::Hash,
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::Not,
};

/// Body of [`Pixel::map_colors_in_place`] for pixel types that are their own color, i.e. every
/// pixel type that is not paletted.
macro_rules! map_colors_per_pixel {
    () => {
        fn map_colors_in_place(
            image: &mut Image<Self>,
            mut f: impl FnMut(Self::Color) -> Self::Color,
        ) {
            image.data.iter_mut().for_each(|pixel| *pixel = f(*pixel));
        }
    };
}

/// Creates pixels by applying a function to each item.
///
/// Every pixel is stored through [`Pixel::store`], unlike when collecting an iterator. This is what
/// allows these loops to be vectorized for [`Rgb`].
pub(crate) fn collect_mapped<T, P: Pixel>(
    items: impl ExactSizeIterator<Item = T>,
    mut f: impl FnMut(T) -> P,
) -> Vec<P> {
    let mut pixels = Vec::with_capacity(items.len());
    extend_mapped(&mut pixels, items, &mut f);
    pixels
}

/// Same as [`collect_mapped`], but adds the pixels to an existing vector.
pub(crate) fn extend_mapped<T, P: Pixel>(
    pixels: &mut Vec<P>,
    items: impl ExactSizeIterator<Item = T>,
    mut f: impl FnMut(T) -> P,
) {
    pixels.reserve(items.len());
    let mut added = 0;
    for (slot, item) in pixels.spare_capacity_mut().iter_mut().zip(items) {
        f(item).store(slot.write(P::default()));
        added += 1;
    }
    // SAFETY: exactly this many pixels after the previous ones were just written
    unsafe { pixels.set_len(pixels.len() + added) }
}

mod sealed {
    use super::{BitPixel, Dynamic, Luma, NoOp, Paletted8, Rgb, Rgba, TrueColor};
    pub trait Sealed {}

    macro_rules! sealed {
        ($($t:ty)+) => {
            $(impl Sealed for $t {})+
        };
    }

    pub trait MaybeSealed {
        const SEALED: bool = false;
    }

    impl<P: Sealed> MaybeSealed for P {
        const SEALED: bool = true;
    }

    sealed!(NoOp BitPixel Luma Rgb Rgba Dynamic);

    impl<C: TrueColor> Sealed for Paletted8<C> {}
}

pub use sealed::MaybeSealed;

/// Represents any type of pixel in an image.
///
/// Generally speaking, the values enclosed inside each pixel are designed to be immutable.
///
/// # Note
/// This does not require [`Not`], because a paletted pixel is a bare index and inverting an index
/// is meaningless. Inverting an image is instead expressed over [`Pixel::Color`], which is the
/// pixel's own type for true-color pixels and the palette's color type for paletted ones.
pub trait Pixel: Copy + Clone + Debug + Default + PartialEq + Eq + Hash + MaybeSealed {
    /// The color type of the pixel.
    const COLOR_TYPE: ColorType;

    /// The bit depth of the pixel.
    const BIT_DEPTH: u8;

    /// The type of a single component in the pixel.
    type Subpixel: Copy + Into<usize>;

    /// The resolved color type of the palette. This is `Self` for non-paletted pixels.
    type Color: Pixel;

    /// The iterator type this pixel uses.
    type Data: IntoIterator<Item = u8> + AsRef<[u8]>;

    /// Resolves the color type of this pixel at runtime. This is used for dynamic color types.
    /// If you are certain the pixel is not dynamic, you can use the [`Self::COLOR_TYPE`] constant
    /// instead.
    fn color_type(&self) -> ColorType {
        Self::COLOR_TYPE
    }

    /// The luminance of the pixel.
    #[must_use]
    fn luminance(&self) -> u8
    where
        Self: Into<Luma>,
    {
        let Luma(value) = (*self).into();

        value
    }

    /// Maps the pixel's components and returns a new pixel with the mapped components.
    ///
    /// Alpha is intentionally mapped separately. If no alpha component exists, the alpha function
    /// is ignored.
    #[must_use]
    fn map_subpixels<F, A>(self, f: F, a: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel;

    /// Applies a color transformation across an entire image in place.
    ///
    /// This exists so that pure per-pixel color functions — inverting, brightening, hue rotation —
    /// can be expressed once and still do the right thing for every storage layout. True-color
    /// pixel types apply `f` to each pixel. Paletted pixel types apply it to each entry of the
    /// image's palette instead and leave the index buffer untouched, which is `O(palette)` rather
    /// than `O(width * height)` and avoids having to resolve colors back to indices at all.
    ///
    /// Prefer the operations built on top of this ([`Image::invert`], [`Image::brighten`],
    /// [`Image::hue_rotate`]) over calling it directly.
    ///
    /// [`Image::invert`]: crate::Image::invert
    /// [`Image::brighten`]: crate::Image::brighten
    /// [`Image::hue_rotate`]: crate::Image::hue_rotate
    fn map_colors_in_place(image: &mut Image<Self>, f: impl FnMut(Self::Color) -> Self::Color);

    /// Creates this pixel from the given color type, bit depth, and data. This may require a lossy
    /// conversion.
    ///
    /// # Errors
    /// * If the color type is not supported by the pixel type.
    /// * An error occurs when trying to convert the data to the pixel type.
    fn from_raw_parts(color_type: ColorType, bit_depth: u8, data: &[u8]) -> Result<Self> {
        Self::from_raw_parts_paletted::<NoOp>(color_type, bit_depth, data, None)
    }

    /// Creates this pixel from the given color type, bit depth, data, and possibly a color palette.
    /// This may require a lossy xonversion.
    ///
    /// A palette should be supplied if the color type is paletted, else `None`.
    ///
    /// # Errors
    /// * If the color type is not supported by the pixel type.
    /// * An error occurs when trying to convert the data to the pixel type.
    #[allow(unused_variables)]
    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        if color_type != Self::COLOR_TYPE {
            return Err(UnsupportedColorType);
        }
        if bit_depth != Self::BIT_DEPTH {
            return Err(UnsupportedColorType);
        }
        Ok(Self::from_bytes(data))
    }

    // noinspection RsConstantConditionIf
    /// Creates this pixel from the given palette and index, but the conversion is done at runtime.
    ///
    /// # Errors
    /// * The pixel index is invalid/out of bounds.
    /// * If the color type is not supported by the pixel type.
    /// * An error occurs when trying to convert the data to the pixel type.
    fn from_arbitrary_palette<P: Pixel>(palette: &[P], index: usize) -> Result<Self> {
        let pixel = palette.get(index).ok_or(InvalidPaletteIndex)?;

        if P::SEALED && P::COLOR_TYPE == ColorType::Dynamic {
            // SAFETY: upheld by the `Sealed` trait
            Ok(Self::from_dynamic(unsafe {
                *std::ptr::from_ref::<P>(pixel).cast()
            }))
        } else {
            Self::from_raw_parts(P::COLOR_TYPE, P::BIT_DEPTH, pixel.as_bytes().as_ref())
        }
    }

    /// Creates this pixel from a raw bytes. This is used internally and is unchecked - it panics
    /// if the data is not of the correct length.
    fn from_bytes(bytes: &[u8]) -> Self;

    /// Turns this pixel into bytes.
    fn as_bytes(&self) -> Self::Data;

    /// Returns the bytes of multiple pixels, which are the same as calling [`Self::as_bytes`] on each
    /// of them. This only copies them if the pixels are not already stored as such.
    #[must_use]
    fn slice_as_bytes(pixels: &[Self]) -> Cow<'_, [u8]> {
        let size = pixels.first().map_or(0, |p| p.as_bytes().as_ref().len());
        let mut bytes = Vec::with_capacity(pixels.len() * size);
        for pixel in pixels {
            bytes.extend_from_slice(pixel.as_bytes().as_ref());
        }
        Cow::Owned(bytes)
    }

    /// Loads this pixel, which is the same as copying it.
    ///
    /// This only exists since copying an entire [`Rgb`] at once cannot be vectorized.
    #[doc(hidden)]
    #[inline]
    #[must_use]
    fn load(&self) -> Self {
        *self
    }

    /// Stores this pixel at the given place, which is the same as assigning it.
    ///
    /// This only exists since assigning an entire [`Rgb`] at once cannot be vectorized.
    #[doc(hidden)]
    #[inline]
    fn store(self, target: &mut Self) {
        *target = self;
    }

    /// Merges this pixel with the given overlay pixel, taking into account alpha.
    #[must_use]
    #[inline]
    fn merge(self, other: Self) -> Self {
        other
    }

    /// Overlays this pixel with the given overlay pixel, abiding by the given overlay mode.
    #[must_use]
    #[inline]
    fn overlay(self, other: Self, mode: OverlayMode) -> Self {
        match mode {
            OverlayMode::Replace => other,
            OverlayMode::Merge => self.merge(other),
        }
    }

    /// Merges this pixel with the given overlay pixel, where the alpha of the overlay pixel is
    /// known. This is used in anti-aliasing.
    #[must_use]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self;

    /// Overlays this pixel with the given overlay pixel, abiding by the given overlay mode with
    /// the given alpha.
    ///
    /// This is used in anti-aliasing.
    #[must_use]
    #[inline]
    fn overlay_with_alpha(self, other: Self, mode: OverlayMode, alpha: u8) -> Self {
        match mode {
            OverlayMode::Replace => other,
            OverlayMode::Merge => self.merge_with_alpha(other, alpha),
        }
    }

    /// Overlays each pixel in a row with the corresponding pixel of another row, abiding by the
    /// given overlay mode.
    ///
    /// This is the same as calling [`Self::overlay`] on each of them, but can be faster.
    #[inline]
    fn overlay_row(row: &mut [Self], other: &[Self], mode: OverlayMode) {
        if mode == OverlayMode::Replace {
            let len = row.len().min(other.len());
            row[..len].copy_from_slice(&other[..len]);
            return;
        }
        for (pixel, other) in row.iter_mut().zip(other) {
            *pixel = pixel.overlay(*other, mode);
        }
    }

    /// Overlays every pixel in a row with the same pixel, abiding by the given overlay mode.
    ///
    /// This is the same as calling [`Self::overlay`] on each of them, but can be faster.
    #[inline]
    fn overlay_row_with(row: &mut [Self], other: Self, mode: OverlayMode) {
        match mode {
            OverlayMode::Replace => row.fill(other),
            OverlayMode::Merge => {
                for pixel in row {
                    *pixel = pixel.merge(other);
                }
            }
        }
    }

    /// Creates this pixel from any dynamic pixel, dynamically at runtime. Different from the
    /// From/Into traits.
    #[allow(unused_variables)]
    #[must_use]
    fn from_dynamic(dynamic: Dynamic) -> Self {
        panic!("cannot convert from dynamic pixel for this pixel type");
    }

    /// Returns this pixel as RGB despite its type. This can panic on some pixel types, you must
    /// be sure this pixel is able to be converted into RGB before using this.
    ///
    /// You should use [`Rgb::from`] or ensure that the pixel is [`TrueColor`], as they are safer
    /// methods, checked at compile time. This is primarily used for internal purposes, for example when an encoder
    /// can guarantee that a pixel is convertable into RGB.
    ///
    /// # Panics
    /// * If the pixel is not convertable into RGB.
    fn as_rgb(&self) -> Rgb;

    /// Returns this pixel as RGBA despite its type. This can panic on some pixel types, you must
    /// be sure this pixel is able to be converted into RGBA before using this.
    ///
    /// You should use [`Rgba::from`] or ensure that the pixel is [`TrueColor`], as they are safer
    /// methods, checked at compile time. This is primarily used for internal purposes, for example
    /// when an encoder can guarantee that a pixel is convertable into RGBA.
    ///
    /// # Panics
    /// * If the pixel is not convertable into RGBA.
    fn as_rgba(&self) -> Rgba;
}

/// Represents a pixel that supports alpha, or transparency values.
pub trait Alpha: Pixel {
    /// Returns the alpha, or opacity level of the pixel.
    ///
    /// This is a value between 0 and 255.
    /// 0 is completely transparent, and 255 is completely opaque.
    #[must_use]
    fn alpha(&self) -> u8;

    /// Clones this pixel with the given alpha value.
    #[must_use]
    fn with_alpha(self, alpha: u8) -> Self;
}

/// Implements [`Pixel::slice_as_bytes`] without copying the pixels.
///
/// This must only be used for types that are `repr(C)` or `repr(transparent)`, and only contain `u8`s
/// in the same order as they are returned by [`Pixel::as_bytes`].
macro_rules! impl_slice_as_bytes {
    () => {
        #[inline]
        fn slice_as_bytes(pixels: &[Self]) -> Cow<'_, [u8]> {
            const {
                assert!(size_of::<Self>() == size_of::<Self::Data>() && align_of::<Self>() == 1);
            }

            // SAFETY: this type only contains `u8`s and has a defined layout without any padding, as
            // checked above. All of the bytes are initialized, and the lifetime is the same.
            Cow::Borrowed(unsafe {
                std::slice::from_raw_parts(pixels.as_ptr().cast(), size_of_val(pixels))
            })
        }
    };
}

/// A pixel type that does and stores nothing. This pixel type is useless and will behave weirdly
/// with your code. This is usually only used for internal or polyfill purposes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct NoOp;

/// Extension of [`NoOp`], used for internal purposes only. This is a ZST that implements
/// `Into<u8>`.
#[derive(Copy, Clone)]
pub struct NoOpSubpixel;

impl From<NoOpSubpixel> for usize {
    #[inline]
    fn from(_: NoOpSubpixel) -> Self {
        0
    }
}

impl Pixel for NoOp {
    const COLOR_TYPE: ColorType = ColorType::Luma;
    const BIT_DEPTH: u8 = 0;

    type Subpixel = NoOpSubpixel;
    type Color = Self;
    type Data = [u8; 0];

    #[inline]
    fn map_subpixels<F, A>(self, _f: F, _a: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        Self
    }

    map_colors_per_pixel!();

    #[inline]
    fn from_bytes(_bytes: &[u8]) -> Self {
        Self
    }

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        []
    }

    #[inline]
    fn merge_with_alpha(self, _other: Self, _alpha: u8) -> Self {
        Self
    }

    fn from_dynamic(_dynamic: Dynamic) -> Self {
        Self
    }

    #[inline]
    fn as_rgb(&self) -> Rgb {
        panic!("NoOp is a private pixel type and should not be used")
    }

    #[inline]
    fn as_rgba(&self) -> Rgba {
        panic!("NoOp is a private pixel type and should not be used")
    }
}

impl Not for NoOp {
    type Output = Self;

    #[inline]
    fn not(self) -> Self::Output {
        Self
    }
}

impl Alpha for NoOp {
    #[inline]
    fn alpha(&self) -> u8 {
        255
    }

    #[inline]
    fn with_alpha(self, _alpha: u8) -> Self {
        Self
    }
}

impl TrueColor for NoOp {
    #[inline]
    fn as_rgb_tuple(&self) -> (u8, u8, u8) {
        (0, 0, 0)
    }

    #[inline]
    fn as_rgba_tuple(&self) -> (u8, u8, u8, u8) {
        (0, 0, 0, 0)
    }

    #[inline]
    fn from_rgb_tuple(_: (u8, u8, u8)) -> Self {
        Self
    }

    #[inline]
    fn from_rgba_tuple(_: (u8, u8, u8, u8)) -> Self {
        Self
    }

    #[inline]
    fn into_rgb(self) -> Rgb {
        Rgb::default()
    }

    #[inline]
    fn into_rgba(self) -> Rgba {
        Rgba::default()
    }
}

macro_rules! propagate_palette {
    ($p:expr, $data:expr) => {{
        if let Some(palette) = $p {
            return Self::from_arbitrary_palette(palette, $data[0] as usize);
        }
    }};
}

/// Represents a single-bit pixel that represents either a pixel that is on or off.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct BitPixel(
    /// Whether the pixel is on.
    pub bool,
);

impl BitPixel {
    /// Returns a new `BitPixel` with the given value.
    #[must_use]
    pub const fn new(value: bool) -> Self {
        Self(value)
    }

    /// Returns the value of the pixel.
    #[must_use]
    #[inline]
    pub const fn value(&self) -> bool {
        self.0
    }

    /// Returns a new `BitPixel` that is on.
    #[must_use]
    pub const fn on() -> Self {
        Self(true)
    }

    /// Returns a new `BitPixel` that is off.
    #[must_use]
    pub const fn off() -> Self {
        Self(false)
    }
}

macro_rules! force_into_impl {
    () => {
        fn as_rgb(&self) -> Rgb {
            (*self).into()
        }

        fn as_rgba(&self) -> Rgba {
            (*self).into()
        }
    };
}

impl Pixel for BitPixel {
    const COLOR_TYPE: ColorType = ColorType::Luma;
    const BIT_DEPTH: u8 = 1;

    type Subpixel = bool;
    type Color = Self;
    type Data = [u8; 1];

    #[inline]
    fn map_subpixels<F, A>(self, f: F, _: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        Self(f(self.0))
    }

    map_colors_per_pixel!();

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        propagate_palette!(palette, data);
        // Before, this supported Luma, however this implicit conversion is not supported anymore
        // as the result will be completely different
        match (color_type, bit_depth, data.is_empty()) {
            (_, 1, false) => Ok(Self(data[0] != 0)),
            _ => Err(UnsupportedColorType),
        }
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes[0] > 127)
    }

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        [if self.0 { 255 } else { 0 }]
    }

    #[inline]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self {
        if alpha < 128 {
            self
        } else {
            other
        }
    }

    fn from_dynamic(dynamic: Dynamic) -> Self {
        match dynamic {
            Dynamic::BitPixel(value) => value,
            Dynamic::Luma(value) => value.into(),
            Dynamic::Rgb(value) => value.into(),
            Dynamic::Rgba(value) => value.into(),
        }
    }

    force_into_impl!();
}

impl Not for BitPixel {
    type Output = Self;

    #[inline]
    fn not(self) -> Self::Output {
        Self(!self.0)
    }
}

/// Rescales big-endian samples from one bit depth to another, mapping the full range of the source
/// depth to the full range of the target depth.
///
/// Samples of 8 bits or less take up one byte each, and 16-bit samples take up two.
#[inline]
fn scale_subpixels(source_depth: u8, target_depth: u8, data: &[u8]) -> Result<Cow<'_, [u8]>> {
    if source_depth == target_depth {
        return Ok(Cow::Borrowed(data));
    }
    rescale_subpixels(source_depth, target_depth, data)
}

fn rescale_subpixels(source_depth: u8, target_depth: u8, data: &[u8]) -> Result<Cow<'_, [u8]>> {
    if !matches!(source_depth, 1 | 2 | 4 | 8 | 16) || !matches!(target_depth, 1 | 2 | 4 | 8 | 16) {
        return Err(DecodingError(format!(
            "cannot convert from a bit depth of {source_depth} to {target_depth}"
        )));
    }

    let source_max = (1_u32 << source_depth) - 1;
    let target_max = (1_u32 << target_depth) - 1;
    let scale = |sample: u32| (sample.min(source_max) * target_max + source_max / 2) / source_max;

    let mut out = Vec::with_capacity(data.len() * 2);
    let mut push = |sample: u32| {
        if target_depth == 16 {
            out.extend_from_slice(&(scale(sample) as u16).to_be_bytes());
        } else {
            out.push(scale(sample) as u8);
        }
    };

    if source_depth == 16 {
        for sample in data.chunks_exact(2) {
            push(u32::from(u16::from_be_bytes([sample[0], sample[1]])));
        }
    } else {
        for &sample in data {
            push(u32::from(sample));
        }
    }
    Ok(Cow::Owned(out))
}

/// Divides the product of two 8-bit values by 255, rounding to nearest.
const fn div_255(value: u32) -> u8 {
    ((value + 127) / 255) as u8
}

/// Whether a pixel is made up of nothing but 8-bit channels, in the order of its color type. All of these
/// are types of this crate, and they are `repr(C)` or `repr(transparent)`.
const fn is_channels<P: Pixel>() -> bool {
    P::SEALED
        && P::BIT_DEPTH == 8
        && matches!(
            P::COLOR_TYPE,
            ColorType::Luma | ColorType::Rgb | ColorType::Rgba
        )
        && size_of::<P>() == P::COLOR_TYPE.channels()
}

/// Returns the bytes that pixels are made up of, or `None` if they are not just made up of channels.
fn channels_of<P: Pixel>(pixels: &[P]) -> Option<&[u8]> {
    // SAFETY: this type only consists of `u8`s without any padding
    is_channels::<P>()
        .then(|| unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast(), size_of_val(pixels)) })
}

/// Turns channels into pixels without copying them, or returns them back if that is not possible.
fn pixels_from_channels<P: Pixel>(
    color_type: ColorType,
    bytes: Vec<u8>,
) -> std::result::Result<Vec<P>, Vec<u8>> {
    if !is_channels::<P>() || color_type != P::COLOR_TYPE {
        return Err(bytes);
    }
    let mut bytes = bytes;
    let len = bytes.len() / size_of::<P>();
    assert_eq!(bytes.len() % size_of::<P>(), 0, "malformed data");
    if bytes.capacity() % size_of::<P>() != 0 {
        bytes.shrink_to_fit();
    }
    if bytes.capacity() % size_of::<P>() != 0 {
        return Err(bytes);
    }
    let capacity = bytes.capacity() / size_of::<P>();
    let mut bytes = ManuallyDrop::new(bytes);
    // SAFETY: this type only consists of `u8`s without any padding, and the allocation has the same
    // size and alignment as one of `capacity` pixels
    Ok(unsafe { Vec::from_raw_parts(bytes.as_mut_ptr().cast(), len, capacity) })
}

/// Converts between channels of the most common types, or returns `None` for all others.
///
/// Every channel is accessed separately, which is what allows for this to be vectorized. That is not the
/// case for functions that receive or return entire pixels.
fn convert_channels(source: &[u8], from: ColorType, to: ColorType) -> Option<Vec<u8>> {
    fn convert<const N: usize, const M: usize>(
        source: &[u8],
        f: impl Fn(&[u8; N], &mut [u8; M]),
    ) -> Vec<u8> {
        let len = source.len() / N * M;
        let mut out = Vec::with_capacity(len);
        let slots = out.spare_capacity_mut()[..len].chunks_exact_mut(M);
        for (slot, source) in slots.zip(source.chunks_exact(N)) {
            // SAFETY: the slot is exactly this large, and all closures below only write to it
            f(source.try_into().unwrap(), unsafe {
                &mut *slot.as_mut_ptr().cast()
            });
        }
        // SAFETY: the closures below initialize every channel
        unsafe { out.set_len(len) }
        out
    }

    Some(match (from, to) {
        (ColorType::Rgb, ColorType::Rgba) => convert(source, |&[r, g, b], out: &mut [u8; 4]| {
            out[0] = r;
            out[1] = g;
            out[2] = b;
            out[3] = 255;
        }),
        (ColorType::Rgba, ColorType::Rgb) => convert(source, |&[r, g, b, _], out: &mut [u8; 3]| {
            out[0] = r;
            out[1] = g;
            out[2] = b;
        }),
        (ColorType::Rgb, ColorType::Luma) => convert(source, |&[r, g, b], out: &mut [u8; 1]| {
            out[0] = luminance(r, g, b);
        }),
        (ColorType::Rgba, ColorType::Luma) => {
            convert(source, |&[r, g, b, _], out: &mut [u8; 1]| {
                out[0] = luminance(r, g, b);
            })
        }
        (ColorType::Luma, ColorType::Rgb) => convert(source, |&[l], out: &mut [u8; 3]| {
            out[0] = l;
            out[1] = l;
            out[2] = l;
        }),
        (ColorType::Luma, ColorType::Rgba) => convert(source, |&[l], out: &mut [u8; 4]| {
            out[0] = l;
            out[1] = l;
            out[2] = l;
            out[3] = 255;
        }),
        _ => return None,
    })
}

/// Converts pixels into another type.
pub(crate) fn convert_pixels<P: Pixel, T: Pixel + From<P>>(pixels: &[P]) -> Vec<T> {
    if is_channels::<T>() {
        let converted = channels_of(pixels)
            .and_then(|bytes| convert_channels(bytes, P::COLOR_TYPE, T::COLOR_TYPE))
            .and_then(|bytes| pixels_from_channels(T::COLOR_TYPE, bytes).ok());
        if let Some(pixels) = converted {
            return pixels;
        }
    }
    collect_mapped(pixels.iter(), |pixel| T::from(pixel.load()))
}

/// Same as [`pixels_from_bytes`], but avoids copying the data if possible.
#[allow(dead_code)] // only used by decoders
pub(crate) fn pixels_from_vec<P: Pixel>(
    color_type: ColorType,
    bit_depth: u8,
    data: Vec<u8>,
) -> Result<Vec<P>> {
    let data = if bit_depth == 8 {
        match pixels_from_channels(color_type, data) {
            Ok(pixels) => return Ok(pixels),
            Err(data) => data,
        }
    } else {
        data
    };
    let pixel_size = color_type.channels() * usize::from(bit_depth.div_ceil(8));
    pixels_from_bytes(color_type, bit_depth, pixel_size, &data)
}

/// Creates pixels from a contiguous buffer of components, each pixel being `pixel_size` bytes.
#[allow(dead_code)] // only used by decoders
pub(crate) fn pixels_from_bytes<P: Pixel>(
    color_type: ColorType,
    bit_depth: u8,
    pixel_size: usize,
    data: &[u8],
) -> Result<Vec<P>> {
    fn collect<P: Pixel, const N: usize>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
    ) -> Result<Vec<P>> {
        if bit_depth == 8 && is_channels::<P>() {
            let converted = convert_channels(data, color_type, P::COLOR_TYPE)
                .and_then(|bytes| pixels_from_channels(P::COLOR_TYPE, bytes).ok());
            if let Some(pixels) = converted {
                return Ok(pixels);
            }
        }

        let chunks = data.chunks_exact(N);
        if color_type == P::COLOR_TYPE && bit_depth == 8 && P::BIT_DEPTH == 8 {
            return Ok(chunks.map(P::from_bytes).collect());
        }

        // Collecting into a `Result` directly loses the size of the iterator, which is needed to
        // allocate the whole buffer up front
        let mut error = None;
        let pixels = chunks
            .map(|chunk| {
                P::from_raw_parts(color_type, bit_depth, chunk).unwrap_or_else(|e| {
                    error.get_or_insert(e);
                    P::default()
                })
            })
            .collect();
        error.map_or(Ok(pixels), Err)
    }

    match pixel_size {
        1 => collect::<P, 1>(color_type, bit_depth, data),
        2 => collect::<P, 2>(color_type, bit_depth, data),
        3 => collect::<P, 3>(color_type, bit_depth, data),
        4 => collect::<P, 4>(color_type, bit_depth, data),
        _ => data
            .chunks_exact(pixel_size)
            .map(|chunk| P::from_raw_parts(color_type, bit_depth, chunk))
            .collect(),
    }
}

/// Resolves palette indices into pixels.
#[allow(dead_code)] // only used by decoders
pub(crate) fn pixels_from_indices<P: Pixel>(
    palette: &[P::Color],
    indices: &[u8],
) -> Result<Vec<P>> {
    let Some(max) = indices.iter().copied().max() else {
        return Ok(Vec::new());
    };
    if max as usize >= palette.len() {
        return Err(InvalidPaletteIndex);
    }

    // With an entry for every possible index, none of them have to be checked again
    let mut lookup = [assume_pixel_from_palette(palette, 0_usize)?; 256];
    for (i, pixel) in lookup[..=max as usize].iter_mut().enumerate() {
        *pixel = assume_pixel_from_palette(palette, i)?;
    }
    Ok(indices.iter().map(|&i| lookup[i as usize]).collect())
}

macro_rules! propagate_data {
    ($data:expr, $expected:expr) => {{
        if $data.len() < $expected {
            return Err(DecodingError(format!(
                "malformed pixel data for {}: expected at least {} component(s) but received {}",
                std::any::type_name::<Self>(),
                $expected,
                $data.len(),
            )));
        }
    }};
    ($data:expr) => {{
        propagate_data!($data, Self::COLOR_TYPE.channels());
    }};
}

/// Represents a luminance pixel that is stored as only one single number representing how bright,
/// or intense, the pixel is.
///
/// This can be thought of as the "unit channel" as this represents only
/// a single channel in which other pixel types can be composed of.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)] // `slice_as_bytes` relies on this
pub struct Luma(
    /// The luminance value of the pixel, between 0 and 255.
    pub u8,
);

impl Pixel for Luma {
    const COLOR_TYPE: ColorType = ColorType::Luma;
    const BIT_DEPTH: u8 = 8;

    type Subpixel = u8;
    type Color = Self;
    type Data = [u8; 1];

    #[inline]
    fn map_subpixels<F, A>(self, f: F, _: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        Self(f(self.0))
    }

    map_colors_per_pixel!();

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        propagate_palette!(palette, data);

        let data = scale_subpixels(bit_depth, Self::BIT_DEPTH, data)?;
        propagate_data!(data);

        match color_type {
            // Currently, losing alpha implicitly is allowed, but I may change my mind about this
            // in the future.
            ColorType::Luma | ColorType::LumaA => Ok(Self(data[0])),
            _ => Err(UnsupportedColorType),
        }
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        Self(bytes[0])
    }

    impl_slice_as_bytes!();

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        [self.0]
    }

    #[allow(clippy::cast_lossless)]
    #[inline]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self {
        let alpha = alpha as u32;
        let sum = self.0 as u32 * (255 - alpha) + other.0 as u32 * alpha;

        Self(div_255(sum))
    }

    fn from_dynamic(dynamic: Dynamic) -> Self {
        match dynamic {
            Dynamic::Luma(value) => value,
            Dynamic::BitPixel(value) => value.into(),
            Dynamic::Rgb(value) => value.into(),
            Dynamic::Rgba(value) => value.into(),
        }
    }

    force_into_impl!();
}

impl Not for Luma {
    type Output = Self;

    #[inline]
    fn not(self) -> Self::Output {
        Self(!self.0)
    }
}

impl Luma {
    /// Creates a new Luma pixel with the given luminance value.
    #[must_use]
    pub const fn new(l: u8) -> Self {
        Self(l)
    }

    /// Returns the luminance value of the pixel.
    #[must_use]
    #[inline]
    pub const fn value(&self) -> u8 {
        self.0
    }
}

/// Represents an RGB pixel.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(C)] // `slice_as_bytes` relies on this
pub struct Rgb {
    /// The red component of the pixel.
    pub r: u8,
    /// The green component of the pixel.
    pub g: u8,
    /// The blue component of the pixel.
    pub b: u8,
}

impl Pixel for Rgb {
    const COLOR_TYPE: ColorType = ColorType::Rgb;
    const BIT_DEPTH: u8 = 8;

    type Subpixel = u8;
    type Color = Self;
    type Data = [u8; 3];

    #[inline]
    fn map_subpixels<F, A>(self, f: F, _: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        Self {
            r: f(self.r),
            g: f(self.g),
            b: f(self.b),
        }
    }

    // This is the same as `map_colors_per_pixel`, but assigns each channel on its own. Copying all
    // 3 bytes at once prevents the loop from being vectorized, which is up to 50x slower.
    fn map_colors_in_place(image: &mut Image<Self>, mut f: impl FnMut(Self::Color) -> Self::Color) {
        for pixel in &mut *image.data {
            let Self { r, g, b } = f(Self {
                r: pixel.r,
                g: pixel.g,
                b: pixel.b,
            });
            pixel.r = r;
            pixel.g = g;
            pixel.b = b;
        }
    }

    #[inline]
    fn load(&self) -> Self {
        Self {
            r: self.r,
            g: self.g,
            b: self.b,
        }
    }

    #[inline]
    fn store(self, target: &mut Self) {
        target.r = self.r;
        target.g = self.g;
        target.b = self.b;
    }

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        propagate_palette!(palette, data);
        let data = scale_subpixels(bit_depth, Self::BIT_DEPTH, data)?;

        match color_type {
            ColorType::Rgb | ColorType::Rgba => {
                propagate_data!(data, 3);
                Ok(Self {
                    r: data[0],
                    g: data[1],
                    b: data[2],
                })
            }
            ColorType::Luma | ColorType::LumaA => {
                propagate_data!(data, 1);
                Ok(Self {
                    r: data[0],
                    g: data[0],
                    b: data[0],
                })
            }
            _ => Err(UnsupportedColorType),
        }
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
        }
    }

    impl_slice_as_bytes!();

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        [self.r, self.g, self.b]
    }

    #[inline]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self {
        Rgba::from_rgb(self)
            .merge_with_alpha(Rgba::from_rgb(other), alpha)
            .into()
    }

    fn from_dynamic(dynamic: Dynamic) -> Self {
        match dynamic {
            Dynamic::Rgb(value) => value,
            Dynamic::Rgba(value) => value.into(),
            Dynamic::BitPixel(value) => value.into(),
            Dynamic::Luma(value) => value.into(),
        }
    }

    force_into_impl!();
}

impl Not for Rgb {
    type Output = Self;

    #[inline]
    fn not(self) -> Self::Output {
        Self {
            r: !self.r,
            g: !self.g,
            b: !self.b,
        }
    }
}

impl Rgb {
    /// Creates a new RGB pixel.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses an RGB pixel from a hex string.
    ///
    /// The hex value can be in one of the following formats:
    /// - RRGGBB
    /// - RGB
    ///
    /// These can be optionally padded with #, for example "#FF0000" is the same as "FF0000".
    ///
    /// # Note
    /// This is a relatively expensive operation. Use [`Rgb::from_u32`] if you know the hex value
    /// (i.e. if you are defining a constant), since you can write a `u32` using an integer literal
    /// of radix 16, e.g. `0xff0000`.
    ///
    /// # Errors
    /// * Received a malformed hex code.
    ///
    /// # See Also
    /// * [`Rgb::from_u32`] for parsing from an integer (better for known hex values).
    pub fn from_hex(hex: impl AsRef<str>) -> Result<Self> {
        let hex = hex.as_ref();

        // Strip # from the hex code
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        // The hex code is sliced by byte below, so it cannot contain multi-byte characters.
        if !hex.is_ascii() {
            return Err(InvalidHexCode(hex.to_string()));
        }

        // Expand the hex code to 6 characters
        //
        // We can use .len() instead of .chars().count() since it's both faster
        // performance-wise and also because characters of a hex-string will never
        // take up more than one byte.
        let hex = if hex.len() == 3 {
            let mut expanded = String::with_capacity(6);

            for c in hex.chars() {
                expanded.push(c);
                expanded.push(c);
            }

            expanded
        } else if hex.len() != 6 {
            return Err(InvalidHexCode(hex.to_string()));
        } else {
            hex.to_string()
        };

        let err = |_| InvalidHexCode(hex.clone());

        Ok(Self {
            r: u8::from_str_radix(&hex[0..2], 16).map_err(err)?,
            g: u8::from_str_radix(&hex[2..4], 16).map_err(err)?,
            b: u8::from_str_radix(&hex[4..6], 16).map_err(err)?,
        })
    }

    /// Resolves the RGB pixel from a 32-bit integer.
    ///
    /// Note that RGB pixels are inherently 24-bits, so the leading 8 bits of the integer are
    /// ignored (they are "padding bits").
    ///
    /// # Examples
    /// ```
    /// # use ril::prelude::*;
    /// const RED: Rgb = Rgb::from_u32(0xff0000);
    /// assert_eq!(RED, Rgb::new(255, 0, 0));
    /// ```
    #[must_use]
    pub const fn from_u32(value: u32) -> Self {
        Self {
            r: (value >> 16) as u8,
            g: (value >> 8) as u8,
            b: value as u8,
        }
    }

    /// Creates a completely black pixel.
    #[must_use]
    pub const fn black() -> Self {
        Self::new(0, 0, 0)
    }

    /// Creates a completely white pixel.
    #[must_use]
    pub const fn white() -> Self {
        Self::new(255, 255, 255)
    }
}

/// Represents an RGBA pixel.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
#[repr(C)] // `slice_as_bytes` relies on this
pub struct Rgba {
    /// The red component of the pixel.
    pub r: u8,
    /// The green component of the pixel.
    pub g: u8,
    /// The blue component of the pixel.
    pub b: u8,
    /// The alpha component of the pixel.
    pub a: u8,
}

/// The amount of pixels that are merged at once.
const MERGE_BLOCK: usize = 32;

impl Pixel for Rgba {
    const COLOR_TYPE: ColorType = ColorType::Rgba;
    const BIT_DEPTH: u8 = 8;

    type Subpixel = u8;
    type Color = Self;
    type Data = [u8; 4];

    #[inline]
    fn store(self, target: &mut Self) {
        target.r = self.r;
        target.g = self.g;
        target.b = self.b;
        target.a = self.a;
    }

    #[inline]
    fn map_subpixels<F, A>(self, f: F, a: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        Self {
            r: f(self.r),
            g: f(self.g),
            b: f(self.b),
            a: a(self.a),
        }
    }

    map_colors_per_pixel!();

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        propagate_palette!(palette, data);
        let data = scale_subpixels(bit_depth, Self::BIT_DEPTH, data)?;

        match color_type {
            ColorType::Rgb => {
                propagate_data!(data, 3);
                Ok(Self {
                    r: data[0],
                    g: data[1],
                    b: data[2],
                    a: 255,
                })
            }
            ColorType::Rgba => {
                propagate_data!(data, 4);
                Ok(Self {
                    r: data[0],
                    g: data[1],
                    b: data[2],
                    a: data[3],
                })
            }
            ColorType::Luma => {
                propagate_data!(data, 1);
                Ok(Self {
                    r: data[0],
                    g: data[0],
                    b: data[0],
                    a: 255,
                })
            }
            ColorType::LumaA => {
                propagate_data!(data, 2);
                Ok(Self {
                    r: data[0],
                    g: data[0],
                    b: data[0],
                    a: data[1],
                })
            }
            _ => Err(UnsupportedColorType),
        }
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
            a: bytes[3],
        }
    }

    impl_slice_as_bytes!();

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        [self.r, self.g, self.b, self.a]
    }

    #[allow(clippy::cast_lossless)]
    #[inline]
    fn merge(self, other: Self) -> Self {
        let (base_a, overlay_a) = (self.a as u32, other.a as u32);
        let inverse_a = 255 - overlay_a;

        // Most images are opaque, in which case the result does not have to be divided by its alpha
        if base_a == 255 {
            return self.merge_opaque(other);
        }
        if overlay_a == 0 {
            return self;
        }

        // These weights, and hence the resulting alpha, are scaled by 255
        let (base_weight, overlay_weight) = (base_a * inverse_a, overlay_a * 255);
        let total = base_weight + overlay_weight;
        let blend = |base: u8, overlay: u8| {
            let sum = base as u32 * base_weight + overlay as u32 * overlay_weight;
            ((sum + total / 2) / total) as u8
        };
        Self {
            r: blend(self.r, other.r),
            g: blend(self.g, other.g),
            b: blend(self.b, other.b),
            a: div_255(total),
        }
    }

    #[allow(clippy::cast_lossless)]
    #[inline]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self {
        self.merge(other.with_alpha(div_255(other.a as u32 * alpha as u32)))
    }

    #[inline]
    fn overlay_with_alpha(self, other: Self, mode: OverlayMode, alpha: u8) -> Self {
        match mode {
            OverlayMode::Replace => other.with_alpha(alpha),
            OverlayMode::Merge => self.merge_with_alpha(other, alpha),
        }
    }

    // Pixels are merged in small blocks, since blocks that are entirely opaque can be vectorized
    fn overlay_row(row: &mut [Self], other: &[Self], mode: OverlayMode) {
        let len = row.len().min(other.len());
        let (row, other) = (&mut row[..len], &other[..len]);
        if mode == OverlayMode::Replace {
            row.copy_from_slice(other);
            return;
        }

        for (row, other) in row.chunks_mut(MERGE_BLOCK).zip(other.chunks(MERGE_BLOCK)) {
            if Self::is_opaque(row) {
                for (pixel, other) in row.iter_mut().zip(other) {
                    *pixel = pixel.merge_opaque(*other);
                }
            } else {
                for (pixel, other) in row.iter_mut().zip(other) {
                    *pixel = pixel.merge(*other);
                }
            }
        }
    }

    fn overlay_row_with(row: &mut [Self], other: Self, mode: OverlayMode) {
        if mode == OverlayMode::Replace {
            row.fill(other);
            return;
        }

        for row in row.chunks_mut(MERGE_BLOCK) {
            if Self::is_opaque(row) {
                for pixel in row {
                    *pixel = pixel.merge_opaque(other);
                }
            } else {
                for pixel in row {
                    *pixel = pixel.merge(other);
                }
            }
        }
    }

    fn from_dynamic(dynamic: Dynamic) -> Self {
        match dynamic {
            Dynamic::Rgba(value) => value,
            Dynamic::Rgb(value) => value.into(),
            Dynamic::Luma(value) => value.into(),
            Dynamic::BitPixel(value) => value.into(),
        }
    }

    force_into_impl!();
}

impl Alpha for Rgba {
    #[inline]
    fn alpha(&self) -> u8 {
        self.a
    }

    #[inline]
    fn with_alpha(mut self, alpha: u8) -> Self {
        self.a = alpha;
        self
    }
}

impl Rgba {
    /// Creates a new RGBA pixel.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Merges a pixel onto this one, which must be fully opaque.
    #[allow(clippy::cast_lossless)]
    #[inline]
    const fn merge_opaque(self, other: Self) -> Self {
        // This cannot overflow, and 16-bit integers allow twice as many pixels to be merged at once
        // compared to `div_255`, which it is otherwise the same as
        const fn blend(base: u8, overlay: u8, alpha: u16) -> u8 {
            let sum = base as u16 * (255 - alpha) + overlay as u16 * alpha + 128;
            ((sum + (sum >> 8)) >> 8) as u8
        }

        let alpha = other.a as u16;
        Self {
            r: blend(self.r, other.r, alpha),
            g: blend(self.g, other.g, alpha),
            b: blend(self.b, other.b, alpha),
            a: 255,
        }
    }

    #[inline]
    fn is_opaque(pixels: &[Self]) -> bool {
        pixels.iter().fold(255, |alpha, pixel| alpha & pixel.a) == 255
    }

    /// Creates an opaque pixel from an RGB pixel.
    #[must_use]
    #[inline]
    pub const fn from_rgb(Rgb { r, g, b }: Rgb) -> Self {
        Self::new(r, g, b, 255)
    }

    /// Parses an RGBA pixel from a hex string.
    ///
    /// The hex value can be in one of the following formats:
    /// - RRGGBBAA
    /// - RRGGBB
    /// - RGBA
    /// - RGB
    ///
    /// These can be optionally padded with #, for example "#FF0000" is the same as as "FF0000".
    ///
    /// # Note
    /// This is a relatively expensive operation. Use [`Rgba::from_u32`] if you know the hex value
    /// (i.e. if you are defining a constant), since you can write a `u32` using an integer literal
    /// of radix 16, e.g. `0xff0000ff`.
    ///
    /// # Errors
    /// * Received a malformed hex code.
    ///
    /// # See Also
    /// * [`Rgba::from_u32`] for parsing from an integer (better for known hex values).
    pub fn from_hex(hex: &str) -> Result<Self> {
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        // The hex code is sliced by byte below, so it cannot contain multi-byte characters.
        if !hex.is_ascii() {
            return Err(InvalidHexCode(hex.to_string()));
        }

        match hex.len() {
            3 | 6 => Rgb::from_hex(hex).map(Self::from_rgb),
            len @ (4 | 8) => {
                let hex = if len == 4 {
                    let mut expanded = String::with_capacity(8);

                    for c in hex.chars() {
                        expanded.push(c);
                        expanded.push(c);
                    }

                    expanded
                } else {
                    hex.to_string()
                };

                let err = |_| InvalidHexCode(hex.clone());

                Ok(Self {
                    r: u8::from_str_radix(&hex[0..2], 16).map_err(err)?,
                    g: u8::from_str_radix(&hex[2..4], 16).map_err(err)?,
                    b: u8::from_str_radix(&hex[4..6], 16).map_err(err)?,
                    a: u8::from_str_radix(&hex[6..8], 16).map_err(err)?,
                })
            }
            _ => Err(InvalidHexCode(hex.to_string())),
        }
    }

    /// Resolves the RGBA pixel from a 32-bit integer (0xRRGGBBAA).
    ///
    /// Consider using [`Rgb::from_u32`] and then [`TrueColor::into_rgba`] if you have a
    /// conventional 24-bit RGB integer, as this method will not properly handle that.
    ///
    /// # Examples
    /// ```
    /// # use ril::prelude::*;
    /// const RED: Rgba = Rgba::from_u32(0xff0000ff);
    /// assert_eq!(RED, Rgba::new(255, 0, 0, 255));
    /// ```
    #[must_use]
    pub const fn from_u32(value: u32) -> Self {
        Self {
            r: (value >> 24) as u8,
            g: (value >> 16) as u8,
            b: (value >> 8) as u8,
            a: value as u8,
        }
    }

    /// Creates a completely transparent pixel.
    #[must_use]
    pub const fn transparent() -> Self {
        Self::new(0, 0, 0, 0)
    }

    /// Creates an opaque black pixel.
    #[must_use]
    pub const fn black() -> Self {
        Self::new(0, 0, 0, 255)
    }

    /// Creates an opaque white pixel.
    #[must_use]
    pub const fn white() -> Self {
        Self::new(255, 255, 255, 255)
    }
}

impl Not for Rgba {
    type Output = Self;

    /// Inverts the color of this pixel. The alpha value is left unchanged.
    #[inline]
    fn not(self) -> Self::Output {
        Self {
            r: !self.r,
            g: !self.g,
            b: !self.b,
            a: self.a,
        }
    }
}

/// Represents a subpixel of a dynamic pixel.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DynamicSubpixel {
    /// A u8 subpixel.
    U8(u8),
    /// A boolean subpixel.
    Bool(bool),
}

macro_rules! impl_num_op {
    ($err:literal; $self:expr, $other:expr; $a:ident, $b:ident; $out:expr) => {{
        match ($self, $other) {
            (DynamicSubpixel::U8($a), DynamicSubpixel::U8($b)) => DynamicSubpixel::U8($out),
            (DynamicSubpixel::Bool(_), DynamicSubpixel::Bool(_)) => panic!(
                "cannot {} DynamicPixel boolean variants. You should try converting to a \
                    concrete pixel type so these runtime panics are not triggered.",
                $err,
            ),
            _ => panic!(
                "cannot {} different or incompatible DynamicSubpixel variants. You should \
                    try converting to a concrete pixel type so these runtime panics are not \
                    triggered.",
                $err,
            ),
        }
    }};
}

impl std::ops::Add for DynamicSubpixel {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        impl_num_op!("add"; self, other; a, b; a + b)
    }
}

impl std::ops::AddAssign for DynamicSubpixel {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl std::ops::Sub for DynamicSubpixel {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        impl_num_op!("subtract"; self, other; a, b; a - b)
    }
}

impl std::ops::SubAssign for DynamicSubpixel {
    fn sub_assign(&mut self, other: Self) {
        *self = *self - other;
    }
}

impl std::ops::Mul for DynamicSubpixel {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        impl_num_op!("multiply"; self, other; a, b; a * b)
    }
}

impl std::ops::MulAssign for DynamicSubpixel {
    fn mul_assign(&mut self, other: Self) {
        *self = *self * other;
    }
}

impl std::ops::Div for DynamicSubpixel {
    type Output = Self;

    fn div(self, other: Self) -> Self {
        impl_num_op!("divide"; self, other; a, b; a / b)
    }
}

impl std::ops::DivAssign for DynamicSubpixel {
    fn div_assign(&mut self, other: Self) {
        *self = *self / other;
    }
}

impl std::ops::Rem for DynamicSubpixel {
    type Output = Self;
    fn rem(self, other: Self) -> Self {
        impl_num_op!("remainder"; self, other; a, b; a % b)
    }
}

impl std::ops::RemAssign for DynamicSubpixel {
    fn rem_assign(&mut self, other: Self) {
        *self = *self % other;
    }
}

impl num_traits::SaturatingAdd for DynamicSubpixel {
    fn saturating_add(&self, v: &Self) -> Self {
        impl_num_op!("saturating_add"; self, v; a, b; a.saturating_add(b))
    }
}

impl num_traits::SaturatingSub for DynamicSubpixel {
    fn saturating_sub(&self, v: &Self) -> Self {
        impl_num_op!("saturating_sub"; self, v; a, b; a.saturating_sub(b))
    }
}

impl num_traits::SaturatingMul for DynamicSubpixel {
    fn saturating_mul(&self, v: &Self) -> Self {
        impl_num_op!("saturating_mul"; self, v; a, b; a.saturating_mul(b))
    }
}

impl From<DynamicSubpixel> for usize {
    #[inline]
    fn from(v: DynamicSubpixel) -> Self {
        match v {
            DynamicSubpixel::U8(v) => v.into(),
            DynamicSubpixel::Bool(v) => v.into(),
        }
    }
}

/// Represents a pixel type that is dynamically resolved.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Dynamic {
    BitPixel(BitPixel),
    Luma(Luma),
    Rgb(Rgb),
    Rgba(Rgba),
}

impl Default for Dynamic {
    fn default() -> Self {
        panic!(
            "Dynamic pixel type must be known, try using a concrete pixel type instead so these \
                runtime panics are not triggered."
        );
    }
}

impl Pixel for Dynamic {
    const COLOR_TYPE: ColorType = ColorType::Dynamic;
    const BIT_DEPTH: u8 = 8;

    type Subpixel = DynamicSubpixel;
    type Color = Self;
    type Data = Vec<u8>;

    fn color_type(&self) -> ColorType {
        match self {
            Self::BitPixel(_) | Self::Luma(_) => ColorType::Luma,
            Self::Rgb(_) => ColorType::Rgb,
            Self::Rgba(_) => ColorType::Rgba,
        }
    }

    // noinspection ALL
    #[inline]
    fn map_subpixels<F, A>(self, f: F, a: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        macro_rules! subpixel {
            ($pixel:expr, $variant:ident) => {{
                ($pixel).map_subpixels(
                    |pixel| match f(DynamicSubpixel::$variant(pixel)) {
                        DynamicSubpixel::$variant(pixel) => pixel,
                        _ => panic!("dynamic subpixel map returned something different"),
                    },
                    |alpha| match a(DynamicSubpixel::$variant(alpha)) {
                        DynamicSubpixel::$variant(alpha) => alpha,
                        _ => panic!("dynamic subpixel map returned something different"),
                    },
                )
            }};
        }

        match self {
            Self::BitPixel(pixel) => Self::BitPixel(subpixel!(pixel, Bool)),
            Self::Luma(pixel) => Self::Luma(subpixel!(pixel, U8)),
            Self::Rgb(pixel) => Self::Rgb(subpixel!(pixel, U8)),
            Self::Rgba(pixel) => Self::Rgba(subpixel!(pixel, U8)),
        }
    }

    map_colors_per_pixel!();

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        bit_depth: u8,
        data: &[u8],
        palette: Option<&[P]>,
    ) -> Result<Self> {
        propagate_palette!(palette, data);

        Ok(if bit_depth == 1 {
            propagate_data!(data, 1);
            Self::BitPixel(BitPixel(data[0] != 0))
        } else {
            let data = scale_subpixels(bit_depth, Self::BIT_DEPTH, data)?;

            match color_type {
                ColorType::Luma | ColorType::LumaA => {
                    propagate_data!(data, 1);
                    Self::Luma(Luma(data[0]))
                }
                ColorType::Rgb => {
                    propagate_data!(data, 3);
                    Self::Rgb(Rgb {
                        r: data[0],
                        g: data[1],
                        b: data[2],
                    })
                }
                ColorType::Rgba => {
                    propagate_data!(data, 4);
                    Self::Rgba(Rgba {
                        r: data[0],
                        g: data[1],
                        b: data[2],
                        a: data[3],
                    })
                }
                _ => return Err(UnsupportedColorType),
            }
        })
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        match bytes.len() {
            1 => Self::Luma(Pixel::from_bytes(bytes)),
            3 => Self::Rgb(Pixel::from_bytes(bytes)),
            4 => Self::Rgba(Pixel::from_bytes(bytes)),
            _ => panic!("Invalid pixel data length"),
        }
    }

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        match self {
            Self::BitPixel(pixel) => pixel.as_bytes().to_vec(),
            Self::Luma(pixel) => pixel.as_bytes().to_vec(),
            Self::Rgb(pixel) => pixel.as_bytes().to_vec(),
            Self::Rgba(pixel) => pixel.as_bytes().to_vec(),
        }
    }

    #[inline]
    fn merge_with_alpha(self, other: Self, alpha: u8) -> Self {
        match (self, other) {
            (Self::BitPixel(pixel), Self::BitPixel(other)) => {
                Self::BitPixel(pixel.merge_with_alpha(other, alpha))
            }
            (Self::Luma(pixel), Self::Luma(other)) => {
                Self::Luma(pixel.merge_with_alpha(other, alpha))
            }
            (Self::Rgb(pixel), Self::Rgb(other)) => Self::Rgb(pixel.merge_with_alpha(other, alpha)),
            (Self::Rgba(pixel), Self::Rgba(other)) => {
                Self::Rgba(pixel.merge_with_alpha(other, alpha))
            }
            _ => panic!("Cannot overlay two foreign pixel types"),
        }
    }

    fn from_dynamic(dynamic: Dynamic) -> Self {
        dynamic
    }

    force_into_impl!();
}

impl Not for Dynamic {
    type Output = Self;

    #[inline]
    fn not(self) -> Self::Output {
        match self {
            Self::BitPixel(pixel) => Self::BitPixel(!pixel),
            Self::Luma(pixel) => Self::Luma(!pixel),
            Self::Rgb(pixel) => Self::Rgb(!pixel),
            Self::Rgba(pixel) => Self::Rgba(!pixel),
        }
    }
}

impl Alpha for Dynamic {
    #[inline]
    fn alpha(&self) -> u8 {
        match self {
            Self::Rgba(pixel) => pixel.alpha(),
            _ => 255,
        }
    }

    #[inline]
    fn with_alpha(self, alpha: u8) -> Self {
        match self {
            Self::Rgba(pixel) => Self::Rgba(pixel.with_alpha(alpha)),
            pixel => pixel,
        }
    }
}

impl Dynamic {
    /// Creates a new dynamic pixel...dynamically, from a concrete pixel.
    ///
    /// # Errors
    /// * The pixel type is not supported.
    pub fn from_pixel<P: Pixel>(pixel: P) -> Result<Self> {
        Self::from_raw_parts(pixel.color_type(), P::BIT_DEPTH, pixel.as_bytes().as_ref())
    }
}

macro_rules! impl_dynamic {
    ($($t:ident),+) => {
        $(
            impl From<Dynamic> for $t {
                fn from(pixel: Dynamic) -> Self {
                    match pixel {
                        Dynamic::BitPixel(pixel) => pixel.into(),
                        Dynamic::Luma(pixel) => pixel.into(),
                        Dynamic::Rgb(pixel) => pixel.into(),
                        Dynamic::Rgba(pixel) => pixel.into(),
                    }
                }
            }

            impl From<$t> for Dynamic {
                fn from(pixel: $t) -> Self {
                    Dynamic::$t(pixel)
                }
            }
        )+
    };
}

impl_dynamic!(BitPixel, Luma, Rgb, Rgba);

impl From<Rgb> for BitPixel {
    #[inline]
    fn from(rgb: Rgb) -> Self {
        Self(rgb.luminance() > 127)
    }
}

impl From<Rgba> for BitPixel {
    #[inline]
    fn from(rgba: Rgba) -> Self {
        Self(rgba.luminance() > 127)
    }
}

macro_rules! impl_from_bitpixel {
    ($($t:ident),+) => {
        $(
            impl From<BitPixel> for $t {
                fn from(pixel: BitPixel) -> Self {
                    if pixel.value() {
                        <$t>::white()
                    } else {
                        <$t>::black()
                    }
                }
            }
        )+
    };
}

impl_from_bitpixel!(Rgb, Rgba);

impl From<BitPixel> for Luma {
    #[inline]
    fn from(bit: BitPixel) -> Self {
        Self(if bit.value() { 255 } else { 0 })
    }
}

impl From<Luma> for BitPixel {
    #[inline]
    fn from(l: Luma) -> Self {
        Self(l.value() > 127)
    }
}

/// Calculates how bright a color is perceived as.
#[inline]
const fn luminance(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8
}

impl From<Rgb> for Luma {
    #[inline]
    fn from(Rgb { r, g, b }: Rgb) -> Self {
        Self(luminance(r, g, b))
    }
}

impl From<Rgba> for Luma {
    #[inline]
    fn from(rgba: Rgba) -> Self {
        Self(Rgb::from(rgba).luminance())
    }
}

impl From<Luma> for Rgb {
    #[inline]
    fn from(Luma(l): Luma) -> Self {
        Self { r: l, g: l, b: l }
    }
}

impl From<Luma> for Rgba {
    #[inline]
    fn from(Luma(l): Luma) -> Self {
        Self {
            r: l,
            g: l,
            b: l,
            a: 255,
        }
    }
}

impl From<Rgba> for Rgb {
    #[inline]
    fn from(Rgba { r, g, b, .. }: Rgba) -> Self {
        Self { r, g, b }
    }
}

impl From<Rgb> for Rgba {
    #[inline]
    fn from(Rgb { r, g, b }: Rgb) -> Self {
        Self { r, g, b, a: 255 }
    }
}

/// A trait representing all pixels that are made up of a fixed amount of 8-bit channels, which is
/// what [filters][crate::filter] operate on.
///
/// This is implemented for [`Luma`], [`Rgb`], and [`Rgba`], and cannot be implemented for other
/// types.
pub trait Channels: Pixel + sealed::Sealed {
    /// The amount of channels, including the alpha channel.
    const CHANNELS: usize = Self::COLOR_TYPE.channels();

    /// Whether the last channel is an alpha channel.
    const HAS_ALPHA: bool = Self::COLOR_TYPE.has_alpha();
}

impl Channels for Luma {}
impl Channels for Rgb {}
impl Channels for Rgba {}

/// A trait representing all pixels that can be safely represented as either RGB or RGBA true color.
pub trait TrueColor: Pixel {
    /// Returns the pixel as an (r, g, b) tuple.
    fn as_rgb_tuple(&self) -> (u8, u8, u8);

    /// Returns the pixel as an (r, g, b, a) tuple.
    fn as_rgba_tuple(&self) -> (u8, u8, u8, u8);

    /// Creates a new pixel from an (r, g, b) tuple.
    fn from_rgb_tuple(rgb: (u8, u8, u8)) -> Self;

    /// Creates a new pixel from an (r, g, b, a) tuple.
    fn from_rgba_tuple(rgba: (u8, u8, u8, u8)) -> Self;

    /// Returns the pixel casted into an Rgb pixel.
    fn into_rgb(self) -> Rgb;

    /// Returns the pixel casted into an Rgba pixel.
    fn into_rgba(self) -> Rgba;
}

#[allow(clippy::trait_duplication_in_bounds)]
impl<P: Pixel + Copy + From<Rgb> + From<Rgba> + Into<Rgb> + Into<Rgba>> TrueColor for P {
    #[inline]
    fn as_rgb_tuple(&self) -> (u8, u8, u8) {
        let Rgb { r, g, b } = (*self).into();

        (r, g, b)
    }

    #[inline]
    fn as_rgba_tuple(&self) -> (u8, u8, u8, u8) {
        let Rgba { r, g, b, a } = (*self).into();

        (r, g, b, a)
    }

    #[inline]
    fn from_rgb_tuple((r, g, b): (u8, u8, u8)) -> Self {
        From::<Rgb>::from(Rgb { r, g, b })
    }

    #[inline]
    fn from_rgba_tuple((r, g, b, a): (u8, u8, u8, u8)) -> Self {
        From::<Rgba>::from(Rgba { r, g, b, a })
    }

    #[inline]
    fn into_rgb(self) -> Rgb {
        self.into()
    }

    #[inline]
    fn into_rgba(self) -> Rgba {
        self.into()
    }
}

#[allow(dead_code)]
pub(crate) fn assume_pixel_from_palette<P, Index: Into<usize>>(
    palette: &[P::Color],
    index: Index,
) -> Result<P>
where
    P: Pixel,
{
    let index = index.into();
    if P::COLOR_TYPE.is_paletted() {
        if index >= palette.len() {
            return Err(InvalidPaletteIndex);
        }
        Ok(P::from_bytes(&[index as u8]))
    } else {
        P::from_arbitrary_palette(palette, index)
    }
}

/// A trait representing a paletted pixel, i.e. a pixel that is nothing more than an index into
/// its image's palette. [`Pixel::Subpixel`] is the type of the palette index.
///
/// The palette itself belongs to the [`Image`], not to the pixel. See [`Paletted8`].
pub trait Paletted: Pixel {
    /// Creates this pixel from the given index.
    fn from_index(index: Self::Subpixel) -> Self;

    /// Returns the index in the palette this pixel is of.
    fn palette_index(&self) -> Self::Subpixel;

    /// Resolves the color of the pixel by looking it up in the given palette.
    ///
    /// # Panics
    /// * The palette index is invalid/out of bounds.
    #[inline]
    fn color(&self, palette: &[Self::Color]) -> Self::Color {
        *palette
            .get(self.palette_index().into())
            .expect("invalid palette index")
    }

    /// Resolves the color of the pixel. Invalid palette values *should* be propagated prior to
    /// to calling this, but it isn't guaranteed, for example if the palette pixel was manually
    /// initialized.
    ///
    /// This results in undefined behavior if the palette index is invalid.
    ///
    /// # Safety
    /// * The palette index must be valid.
    unsafe fn color_unchecked(&self, palette: &[Self::Color]) -> Self::Color {
        *palette.get_unchecked(self.palette_index().into())
    }
}

/// A pixel holding an 8-bit index into a palette of `C` colors.
///
/// This is exactly one byte wide and carries no lifetime: the palette lives on the [`Image`], not
/// on the pixel, so a paletted image costs 1 byte per pixel plus one shared palette rather than a
/// palette reference per pixel. That also makes this type [`Copy`], [`Default`], and freely
/// constructible from raw bytes.
///
/// Because a bare index means nothing on its own, resolving a color needs both halves. Use the
/// methods on [`Image<Paletted8<C>>`][Image] — [`color_at`], [`resolved_pixels`], [`palette`] — or
/// the [`Paletted`] trait if you already hold the palette.
///
/// [`color_at`]: Image::color_at
/// [`resolved_pixels`]: Image::resolved_pixels
/// [`palette`]: Image::palette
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
/// assert_eq!(std::mem::size_of::<Paletted8<Rgb>>(), 1);
/// assert_eq!(image.color_at(1, 1), Rgb::white());
/// # Ok(())
/// # }
/// ```
#[derive(Copy, Clone, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Paletted8<C: TrueColor>(pub u8, PhantomData<C>);

impl<C: TrueColor> Paletted8<C> {
    /// Creates a new paletted pixel pointing at the given palette index.
    #[must_use]
    pub const fn new(index: u8) -> Self {
        Self(index, PhantomData)
    }

    /// Returns the palette index this pixel holds.
    #[must_use]
    #[inline]
    pub const fn index(self) -> u8 {
        self.0
    }

    /// Pairs this index with a palette, producing a short-lived [`Resolved`] view that can resolve
    /// the actual color.
    #[must_use]
    pub const fn resolve(self, palette: &[C]) -> Resolved<'_, C> {
        Resolved::new(self.0, palette)
    }
}

impl<C: TrueColor> Debug for Paletted8<C> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Paletted8").field(&self.0).finish()
    }
}

/// Panics with a message pointing at the palette-aware alternative, for [`Pixel`] methods that
/// cannot be answered by an index alone.
macro_rules! palette_unsupported {
    ($action:literal, $alternative:literal) => {{
        panic!(concat!(
            "cannot ",
            $action,
            " a paletted pixel: an index has no color context. ",
            "Use ",
            $alternative,
            " instead.",
        ),)
    }};
}

impl<C: TrueColor> Pixel for Paletted8<C> {
    const COLOR_TYPE: ColorType = C::COLOR_TYPE.paletted();
    const BIT_DEPTH: u8 = 8;

    type Subpixel = u8;
    type Color = C;
    type Data = [u8; 1];

    #[inline]
    fn map_subpixels<F, A>(self, _f: F, _a: A) -> Self
    where
        F: Fn(Self::Subpixel) -> Self::Subpixel,
        A: Fn(Self::Subpixel) -> Self::Subpixel,
    {
        palette_unsupported!(
            "map the subpixels of",
            "`Image::map_colors` or `Image::palette_mut`"
        )
    }

    /// Applies `f` to the image's palette rather than to its pixels.
    ///
    /// This is `O(palette)` instead of `O(width * height)`: a 4K image with a 256-color palette
    /// takes 256 operations rather than 8.3 million, and the index buffer is never touched.
    fn map_colors_in_place(image: &mut Image<Self>, mut f: impl FnMut(C) -> C) {
        if let Some(palette) = image.palette_mut() {
            for color in palette {
                *color = f(*color);
            }
        }
    }

    fn from_raw_parts_paletted<P: Pixel>(
        color_type: ColorType,
        _bit_depth: u8,
        data: &[u8],
        _palette: Option<&[P]>,
    ) -> Result<Self> {
        // Anything else is a color, which cannot be interpreted as an index
        if !color_type.is_paletted() {
            return Err(UnsupportedColorType);
        }
        propagate_data!(data, 1);
        Ok(Self::new(data[0]))
    }

    #[inline]
    fn from_bytes(bytes: &[u8]) -> Self {
        Self::new(bytes[0])
    }

    impl_slice_as_bytes!();

    #[inline]
    fn as_bytes(&self) -> Self::Data {
        [self.0]
    }

    #[inline]
    fn merge_with_alpha(self, _other: Self, _alpha: u8) -> Self {
        palette_unsupported!("merge", "`Image::edit_colors` with a `PaletteResolver`")
    }

    fn from_dynamic(_dynamic: Dynamic) -> Self {
        palette_unsupported!("build", "`Image::quantize`")
    }

    #[inline]
    fn as_rgb(&self) -> Rgb {
        palette_unsupported!("convert to RGB from", "`Image::color_at`")
    }

    #[inline]
    fn as_rgba(&self) -> Rgba {
        palette_unsupported!("convert to RGBA from", "`Image::color_at`")
    }
}

impl<C: TrueColor> Paletted for Paletted8<C> {
    #[inline]
    fn from_index(index: u8) -> Self {
        Self::new(index)
    }

    #[inline]
    fn palette_index(&self) -> u8 {
        self.0
    }
}
