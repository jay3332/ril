//! Contains encoder and decoder implementations for various image formats.

#[cfg(feature = "gif")]
pub mod gif;
#[cfg(feature = "jpeg")]
pub mod jpeg;
#[cfg(feature = "png")]
pub mod png;
#[cfg(feature = "webp")]
pub mod webp;

/// Returns the pixels of an image as bytes, converting each one with `convert` unless they are already
/// made up of the same channels.
///
/// The pixels of paletted images are only indices, so those are looked up in the palette first and
/// `convert_color` is used instead.
#[cfg(any(feature = "jpeg", feature = "webp"))]
fn color_bytes<P: crate::Pixel, const N: usize>(
    image: crate::ImageView<'_, P>,
    convert: impl Fn(&P) -> [u8; N],
    convert_color: impl Fn(&P::Color) -> [u8; N],
) -> crate::Result<std::borrow::Cow<'_, [u8]>> {
    let pixels = image.data();
    if !P::COLOR_TYPE.is_paletted() {
        let is_same = matches!(
            (P::COLOR_TYPE, N),
            (ColorType::Rgb, 3) | (ColorType::Rgba, 4)
        );
        if is_same && P::BIT_DEPTH == 8 {
            let bytes = image.bytes();
            // Encoders written in C rely on this being correct
            assert_eq!(bytes.len(), pixels.len() * N, "invalid amount of bytes");
            return Ok(bytes);
        }

        let mut out = Vec::with_capacity(pixels.len() * N);
        for pixel in &*pixels {
            out.extend_from_slice(&convert(pixel));
        }
        return Ok(out.into());
    }

    let palette = image
        .palette()
        .ok_or_else(|| crate::Error::EncodingError("paletted image has no palette".to_string()))?
        .iter()
        .map(convert_color)
        .collect::<Vec<_>>();

    let mut out = Vec::with_capacity(pixels.len() * N);
    for pixel in &*pixels {
        let index = pixel.as_bytes().as_ref()[0] as usize;
        out.extend_from_slice(
            palette
                .get(index)
                .ok_or(crate::Error::InvalidPaletteIndex)?,
        );
    }
    Ok(out.into())
}

/// Converts an image dimension or offset for formats which store them as 16-bit integers.
#[cfg(any(feature = "jpeg", feature = "gif"))]
fn dimension_to_u16(value: u32, format: &str) -> crate::Result<u16> {
    u16::try_from(value).map_err(|_| {
        crate::Error::EncodingError(format!(
            "{format} images cannot be larger than {max}x{max}, but received a dimension of {value}",
            max = u16::MAX,
        ))
    })
}

/// Represents an arbitrary color type. Note that this does not store the bit-depth or the type used
/// to store the value of each channel, although it can specify the number of channels.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum ColorType {
    /// A single-channel pixel that holds one value, typically representing luminance. Typically
    /// used for grayscale images.
    Luma,
    /// A two-channel [`Luma`][Self::Luma] pixel that holds an additional alpha value, for transparency.
    LumaA,
    /// A three-channel pixel that holds red, green, and blue values. This is a common pixel type
    /// used for true-color images.
    Rgb,
    /// A four-channel pixel that holds red, green, blue, and alpha values. This is a common pixel
    /// used for true-color images with transparency.
    Rgba,
    /// A single-channel pixel that holds an index into a palette of RGB colors.
    PaletteRgb,
    /// A single-channel pixel that holds an index into a palette of RGBA colors.
    PaletteRgba,
    /// Dynamic color type that can be used to store any color type. The bit depth of all color
    /// types this can represent should be the same, for example an 8-bit dynamic pixel cannot
    /// represent Rgb16.
    ///
    /// This is never used during decoding. When encoding, this should not be resolved statically
    /// but instead during runtime, where the color type is known.
    Dynamic,
}

impl ColorType {
    /// Returns the number of channels in this color type.
    #[must_use]
    pub const fn channels(&self) -> usize {
        match self {
            Self::Luma | Self::PaletteRgb | Self::PaletteRgba => 1,
            Self::LumaA => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
            Self::Dynamic => 0,
        }
    }

    /// Returns whether this color type can have a dynamic alpha value.
    #[must_use]
    pub const fn has_alpha(&self) -> bool {
        matches!(
            self,
            Self::LumaA | Self::Rgba | Self::PaletteRgba | Self::Dynamic
        )
    }

    #[must_use]
    pub const fn is_paletted(&self) -> bool {
        matches!(self, Self::PaletteRgb | Self::PaletteRgba)
    }

    /// Returns the paletted color type that indexes into a palette of this color type.
    ///
    /// # Panics
    /// * This color type cannot be used as a palette color.
    #[must_use]
    pub const fn paletted(&self) -> Self {
        match self {
            Self::Luma | Self::Rgb => Self::PaletteRgb,
            Self::LumaA | Self::Rgba => Self::PaletteRgba,
            _ => panic!("this color type cannot be used as a palette color"),
        }
    }

    #[must_use]
    pub const fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic)
    }
}
