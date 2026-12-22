use super::{color_bytes, dimension_to_u16, ColorType};
use crate::{
    codec::jpeg::{decode_jpeg, encode_jpeg, Color, Layout},
    encode::{self, Decoder, Encoder},
    pixel::pixels_from_vec,
    Error, Image, ImageFormat, Pixel, Result, SingleFrameIterator,
};

use std::{
    io::{Read, Write},
    marker::PhantomData,
};

/// JPEG encoder options.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct JpegEncoderOptions {
    quality: u8,
}

impl Default for JpegEncoderOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl JpegEncoderOptions {
    /// Creates a new encoder with default settings.
    #[must_use]
    pub const fn new() -> Self {
        Self { quality: 90 }
    }

    /// Sets the quality of the encoded image. Must be between 0 and 100.
    ///
    /// # Panics
    /// * Quality is not between 0 and 100.
    #[must_use]
    pub fn with_quality(self, quality: u8) -> Self {
        assert!(quality <= 100, "quality must be between 0 and 100");

        unsafe { self.with_quality_unchecked(quality) }
    }

    /// Sets the quality of the encoded image. Should be between 0 and 100, but this doesn't
    /// check for that.
    ///
    /// # Safety
    /// Make sure `quality` is at most 100.
    ///
    /// # See Also
    /// * [`with_quality`][Self::with_quality] for the safe, checked version of this method.
    #[must_use]
    pub const unsafe fn with_quality_unchecked(mut self, quality: u8) -> Self {
        self.quality = quality;
        self
    }
}

enum JpegSpecialCase {
    L1,
    LA1,
    None,
}

/// Encodes JPEG images.
pub struct JpegEncoder<P: Pixel, W: Write> {
    native_color_type: ColorType,
    layout: Layout,
    special_case: JpegSpecialCase,
    quality: u8,
    writer: Option<W>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> Encoder<P, W> for JpegEncoder<P, W> {
    type Config = JpegEncoderOptions;

    fn new(dest: W, metadata: impl encode::HasEncoderMetadata<Self::Config, P>) -> Result<Self> {
        let sample = (metadata.color_type(), metadata.bit_depth());
        let layout = match sample {
            (ColorType::Rgb | ColorType::PaletteRgb, 8) => Layout::Rgb,
            (ColorType::Rgba | ColorType::PaletteRgba, 8) => Layout::Rgba,
            // Just like how Rgba strips into Rgb, perform the same thing here manually
            (ColorType::Luma, 1 | 8) | (ColorType::LumaA, 8) => Layout::Luma,
            _ => return Err(Error::UnsupportedColorType),
        };
        let special_case = match sample {
            (ColorType::Luma, 1) => JpegSpecialCase::L1,
            (ColorType::LumaA, 1) => JpegSpecialCase::LA1,
            _ => JpegSpecialCase::None,
        };

        Ok(Self {
            native_color_type: metadata.color_type(),
            layout,
            special_case,
            quality: metadata.config().quality,
            writer: Some(dest),
            _marker: PhantomData,
        })
    }

    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> Result<()> {
        let image = frame.image();
        let width = dimension_to_u16(image.width(), "JPEG")?;
        let height = dimension_to_u16(image.height(), "JPEG")?;

        let mut data = match self.native_color_type {
            ColorType::PaletteRgb => {
                color_bytes(image, |p| p.as_rgb().as_bytes(), |c| c.as_rgb().as_bytes())?
            }
            ColorType::PaletteRgba => color_bytes(
                image,
                |p| p.as_rgba().as_bytes(),
                |c| c.as_rgba().as_bytes(),
            )?,
            _ => image.bytes(),
        };

        match self.special_case {
            JpegSpecialCase::L1 => data
                .to_mut()
                .iter_mut()
                .for_each(|p| *p = if *p > 0 { 255 } else { 0 }),
            JpegSpecialCase::LA1 => data = data.iter().copied().step_by(2).collect(),
            JpegSpecialCase::None => (),
        }

        let mut writer = self.writer.take().ok_or_else(|| {
            Error::EncodingError("JPEG cannot encode multiple frames".to_string())
        })?;
        if width == 0 || height == 0 {
            return Err(Error::EmptyImageError);
        }
        let out = encode_jpeg(
            (width, height),
            self.layout,
            &data,
            self.quality,
            Vec::new(),
        );
        writer.write_all(&out)?;
        writer.flush()?;
        Ok(())
    }

    // no-op
    fn finish(self) -> Result<()> {
        Ok(())
    }
}

/// Decodes JPEG images.
#[derive(Default)]
pub struct JpegDecoder<P: Pixel, R: Read> {
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> JpegDecoder<P, R> {
    /// Creates a new decoder with the default settings.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

impl<P: Pixel, R: Read> Decoder<P, R> for JpegDecoder<P, R> {
    type Sequence = SingleFrameIterator<P>;

    fn decode(&mut self, mut stream: R) -> Result<Image<P>> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data)?;
        let image = decode_jpeg(&data).map_err(|err| Error::DecodingError(err.to_string()))?;

        let (color_type, bit_depth) = match image.color {
            Color::Luma => (ColorType::Luma, 8),
            Color::Luma16 => (ColorType::Luma, 16),
            Color::Rgb => (ColorType::Rgb, 8),
        };
        let data = pixels_from_vec(color_type, bit_depth, image.data)?;
        Image::from_decoded(image.width, image.height, data, ImageFormat::Jpeg, None)
    }

    fn decode_sequence(&mut self, stream: R) -> Result<Self::Sequence> {
        let image = self.decode(stream)?;

        Ok(SingleFrameIterator::new(image))
    }
}
