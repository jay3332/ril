use super::{color_bytes, dimension_to_u16, ColorType};
use crate::pixel::pixels_from_bytes;
use crate::{
    encode::{self, Decoder, Encoder},
    Error, Image, ImageFormat, Pixel, Result, SingleFrameIterator,
};

use jpeg_decoder::PixelFormat as DecoderPixelFormat;
use jpeg_encoder::ColorType as EncoderColorType;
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
    /// * [`with_quality`] for the safe, checked version of this method.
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

/// A JPEG encoder interface over [`jpeg_encoder::Encoder`].
pub struct JpegEncoder<P: Pixel, W: Write> {
    native_color_type: ColorType,
    color_type: EncoderColorType,
    special_case: JpegSpecialCase,
    quality: u8,
    writer: Option<W>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> Encoder<P, W> for JpegEncoder<P, W> {
    type Config = JpegEncoderOptions;

    fn new(dest: W, metadata: impl encode::HasEncoderMetadata<Self::Config, P>) -> Result<Self> {
        let sample = (metadata.color_type(), metadata.bit_depth());
        let color_type = match sample {
            (ColorType::Rgb | ColorType::PaletteRgb, 8) => EncoderColorType::Rgb,
            (ColorType::Rgba | ColorType::PaletteRgba, 8) => EncoderColorType::Rgba,
            // Just like how Rgba strips into Rgb, perform the same thing here manually
            (ColorType::Luma, 1 | 8) | (ColorType::LumaA, 8) => EncoderColorType::Luma,
            _ => return Err(Error::UnsupportedColorType),
        };
        let special_case = match sample {
            (ColorType::Luma, 1) => JpegSpecialCase::L1,
            (ColorType::LumaA, 1) => JpegSpecialCase::LA1,
            _ => JpegSpecialCase::None,
        };

        Ok(Self {
            native_color_type: metadata.color_type(),
            color_type,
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
            _ => image
                .data()
                .iter()
                .flat_map(P::as_bytes)
                .collect::<Vec<_>>(),
        };

        match self.special_case {
            JpegSpecialCase::L1 => data
                .iter_mut()
                .for_each(|p| *p = if *p > 0 { 255 } else { 0 }),
            JpegSpecialCase::LA1 => data = data.into_iter().step_by(2).collect(),
            JpegSpecialCase::None => (),
        }

        let encoder = jpeg_encoder::Encoder::new(
            self.writer.take().ok_or_else(|| {
                Error::EncodingError("JPEG cannot encode multiple frames".to_string())
            })?,
            self.quality,
        );
        encoder.encode(&data, width, height, self.color_type)?;
        Ok(())
    }

    // no-op
    fn finish(self) -> Result<()> {
        Ok(())
    }
}

/// A JPEG decoder interface over [`jpeg_decoder::Decoder`].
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

    #[allow(clippy::cast_lossless)]
    fn decode(&mut self, stream: R) -> Result<Image<P>> {
        let mut decoder = jpeg_decoder::Decoder::new(stream);
        let data = decoder.decode()?;

        let info = decoder.info().unwrap();
        let (color_type, bit_depth) = match info.pixel_format {
            DecoderPixelFormat::L8 => (ColorType::Luma, 8),
            DecoderPixelFormat::L16 => (ColorType::Luma, 16),
            DecoderPixelFormat::RGB24 | DecoderPixelFormat::CMYK32 => (ColorType::Rgb, 8),
        };
        let perform_conversion = info.pixel_format == jpeg_decoder::PixelFormat::CMYK32;

        let pixel_size = info.pixel_format.pixel_bytes();
        let data = if perform_conversion || bit_depth == 16 {
            data.chunks_exact(pixel_size)
                .map(|chunk| {
                    if bit_depth == 16 {
                        // The decoder yields native-endian samples, but raw parts are big-endian
                        let sample = u16::from_ne_bytes([chunk[0], chunk[1]]).to_be_bytes();
                        return P::from_raw_parts(color_type, bit_depth, &sample);
                    }

                    let c = chunk[0] as f32 / 255.0;
                    let y = chunk[1] as f32 / 255.0;
                    let m = chunk[2] as f32 / 255.0;
                    let k = chunk[3] as f32 / 255.0;

                    let rgb = [
                        (255.0 * (1.0 - c) * (1.0 - k)).round() as u8,
                        (255.0 * (1.0 - y) * (1.0 - k)).round() as u8,
                        (255.0 * (1.0 - m) * (1.0 - k)).round() as u8,
                    ];
                    P::from_raw_parts(color_type, bit_depth, &rgb)
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            pixels_from_bytes(color_type, bit_depth, pixel_size, &data)?
        };

        Image::from_decoded(
            info.width as u32,
            info.height as u32,
            data,
            ImageFormat::Jpeg,
            None,
        )
    }

    fn decode_sequence(&mut self, stream: R) -> Result<Self::Sequence> {
        let image = self.decode(stream)?;

        Ok(SingleFrameIterator::new(image))
    }
}
