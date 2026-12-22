use super::ColorType;
use crate::{
    codec::{
        deflate::Level,
        png::{Color, Filter, FrameControl, Header, PngReader, PngWriter},
    },
    encode::{self, Decoder, Encoder, FrameIterator},
    pixel::{pixels_from_indices, pixels_from_vec},
    DisposalMethod, Dynamic, Error, Frame, Image, ImageFormat, ImageView, LoopCount, Pixel, Rgb,
    Rgba,
};

use std::{
    io::{Read, Write},
    marker::PhantomData,
    sync::Arc,
    time::Duration,
};

/// How much effort is put into making PNGs smaller. None of these affect the quality of the image.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Compression {
    /// Does not compress the image at all.
    None,
    /// Compresses the image as fast as possible. Photos are only slightly larger than with
    /// [`Self::Balanced`], while other images can end up up to 1.5 times as large.
    #[default]
    Fast,
    /// A balance between the size and how long it takes to encode the image.
    Balanced,
    /// Makes the image as small as possible, which takes a lot longer.
    Best,
}

/// The filter that is applied to each row of a PNG before compressing it, which makes it easier to
/// compress.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum FilterType {
    /// Does not filter anything, which works well for images with only a few colors.
    NoFilter,
    /// Stores the difference to the pixel on the left.
    Sub,
    /// Stores the difference to the pixel above.
    Up,
    /// Stores the difference to the average of the pixels on the left and above.
    Avg,
    /// Stores the difference to the pixel on the left, above, or above that one on the left, depending on
    /// which one should be the most similar.
    Paeth,
    /// Chooses the best filter for each row. For paletted images this is the same as [`Self::NoFilter`],
    /// since the difference between two indices does not mean anything.
    #[default]
    Adaptive,
}

/// PNG configuration options for [`PngEncoder`].
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PngEncoderOptions {
    /// The filter type to use.
    pub filter: FilterType,
    /// The compression to use.
    pub compression: Compression,
}

impl PngEncoderOptions {
    /// Creates a new set of options with the default settings, which are
    /// [`FilterType::Adaptive`] and [`Compression::Fast`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            filter: FilterType::Adaptive,
            compression: Compression::Fast,
        }
    }

    /// Sets the filter type to use.
    #[must_use]
    pub const fn with_filter(mut self, value: FilterType) -> Self {
        self.filter = value;
        self
    }

    /// Sets the compression level to use.
    #[must_use]
    pub const fn with_compression(mut self, value: Compression) -> Self {
        self.compression = value;
        self
    }
}

/// Encodes PNG images and animations.
///
/// # Note
/// You **must** anticipate the frame and loop counts of the sequence with
/// [`crate::EncoderMetadata::with_sequence`] before calling [`PngEncoder::add_frame`].
/// See [`Encoder#anticipating-frame-and-loop-counts`] for more information.
pub struct PngEncoder<P: Pixel, W: Write> {
    dest: W,
    writer: PngWriter,
    dimensions: (u32, u32),
    palette: Option<Arc<[P::Color]>>,
    /// The amount of frames of an animation.
    frame_count: Option<u32>,
}

/// Packs single-bit pixels into bytes. Rows always start at a new byte.
fn pack_bits<P: Pixel>(image: ImageView<'_, P>) -> Vec<u8> {
    image
        .rows()
        .flat_map(|row| row.chunks(8))
        .map(|chunk| {
            chunk.iter().enumerate().fold(0, |byte, (i, pixel)| {
                byte | (u8::from(pixel.as_bytes().as_ref()[0] > 127) << (7 - i))
            })
        })
        .collect()
}

impl<P: Pixel, W: Write> Encoder<P, W> for PngEncoder<P, W> {
    type Config = PngEncoderOptions;

    fn new(
        mut dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        let color = match metadata.color_type() {
            ColorType::Luma => Color::Luma,
            ColorType::LumaA => Color::LumaA,
            ColorType::Rgb => Color::Rgb,
            ColorType::Rgba => Color::Rgba,
            ColorType::PaletteRgb | ColorType::PaletteRgba => Color::Indexed,
            ColorType::Dynamic => return Err(Error::UnsupportedColorType),
        };
        let dimensions = (metadata.width(), metadata.height());
        let header = Header {
            width: dimensions.0,
            height: dimensions.1,
            color,
            depth: metadata.bit_depth(),
            interlaced: false,
        };
        if header.width == 0 || header.height == 0 {
            return Err(Error::EmptyImageError);
        }

        let palette = metadata.palette().map(Arc::<[P::Color]>::from);
        let colors = if color == Color::Indexed {
            let palette = palette.as_deref().expect("no palette for paletted image?");
            let has_alpha = metadata.color_type() == ColorType::PaletteRgba;
            // PLTE entries are always 3 bytes, so the palette color type is normalized to RGB
            // rather than written out in its own representation.
            let colors = palette.iter().flat_map(|p| p.as_rgb().as_bytes());
            let alpha =
                has_alpha.then(|| palette.iter().map(|p| p.as_rgba().a).collect::<Vec<_>>());
            Some((colors.collect::<Vec<_>>(), alpha))
        } else {
            None
        };

        let sequence = metadata.sequence();
        let animation = sequence.map(|(len, loops)| (len as u32, loops.count_or_zero()));
        if animation.is_some_and(|(len, _)| len == 0) {
            return Err(Error::EmptyImageError);
        }

        let config = metadata.config();
        let is_simple = color == Color::Indexed || header.depth < 8;
        let level = match config.compression {
            Compression::None => Level::Stored,
            Compression::Fast if !is_simple => Level::Fast,
            Compression::Fast => Level::Matches {
                depth: 8,
                good_length: 32,
            },
            Compression::Balanced => Level::Matches {
                depth: 24,
                good_length: 64,
            },
            Compression::Best => Level::Matches {
                depth: 512,
                good_length: 258,
            },
        };
        let filter = match config.filter {
            // There is no point in filtering anything that is not compressed
            _ if config.compression == Compression::None => Filter::None,
            FilterType::Adaptive if is_simple => Filter::None,
            FilterType::NoFilter => Filter::None,
            FilterType::Sub => Filter::Sub,
            FilterType::Up => Filter::Up,
            FilterType::Avg => Filter::Average,
            FilterType::Paeth => Filter::Paeth,
            FilterType::Adaptive => Filter::Adaptive,
        };

        let mut out = Vec::new();
        let colors = colors
            .as_ref()
            .map(|(colors, alpha)| (&colors[..], alpha.as_deref()));
        let writer = PngWriter::new(header, colors, animation, level, filter, &mut out);
        dest.write_all(&out)?;

        Ok(Self {
            dest,
            writer,
            dimensions,
            palette,
            frame_count: animation.map(|(len, _)| len),
        })
    }

    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        let image = frame.image();
        let (width, height) = image.dimensions();
        let (x, y) = frame.offset();

        let is_first = self.writer.frames() == 0;
        if is_first && ((width, height) != self.dimensions || (x, y) != (0, 0)) {
            return Err(Error::EncodingError(format!(
                "the first frame of a PNG must cover the whole {}x{} canvas",
                self.dimensions.0, self.dimensions.1,
            )));
        }
        if self.writer.frames() >= self.frame_count.unwrap_or(1) {
            return Err(Error::EncodingError(
                "PNG has more frames than specified by its metadata".to_string(),
            ));
        }
        let fits =
            |offset: u32, len: u32, max: u32| offset.checked_add(len).is_some_and(|end| end <= max);
        if !fits(x, width, self.dimensions.0) || !fits(y, height, self.dimensions.1) {
            return Err(Error::EncodingError(
                "frames of a PNG cannot be outside of the canvas".to_string(),
            ));
        }
        // There is only one palette in the file, and it has already been written.
        if P::COLOR_TYPE.is_paletted() {
            let shared = self.palette.as_deref().unwrap_or_default();
            if !shared.starts_with(image.palette().unwrap_or_default()) {
                return Err(Error::EncodingError(
                    "all frames of a paletted PNG must share the same palette, \
                     try converting the frames to true color first"
                        .to_string(),
                ));
            }
        }

        let control = self.frame_count.map(|_| FrameControl {
            width,
            height,
            x,
            y,
            delay: frame.delay().map_or((0, 1000), |delay| {
                u16::try_from(delay.as_millis()).map_or_else(
                    // Too long for millisecond precision
                    |_| (delay.as_secs().try_into().unwrap_or(u16::MAX), 1),
                    |millis| (millis, 1000),
                )
            }),
            dispose: match frame.disposal() {
                None | Some(DisposalMethod::None) => 0,
                Some(DisposalMethod::Background) => 1,
                Some(DisposalMethod::Previous) => 2,
            },
        });
        let data = if P::BIT_DEPTH == 1 {
            pack_bits(image).into()
        } else {
            image.bytes()
        };

        let mut out = Vec::with_capacity(data.len() / 2);
        self.writer.write_frame(&data, control, &mut out);
        self.dest.write_all(&out)?;
        Ok(())
    }

    fn finish(mut self) -> crate::Result<()> {
        if self.writer.frames() < self.frame_count.unwrap_or(1) {
            return Err(Error::EncodingError(
                "PNG has less frames than specified by its metadata".to_string(),
            ));
        }
        let mut out = Vec::new();
        PngWriter::finish(&mut out);
        self.dest.write_all(&out)?;
        self.dest.flush()?;
        Ok(())
    }
}

/// Decodes PNG images and animations.
pub struct PngDecoder<P: Pixel, R: Read> {
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> PngDecoder<P, R> {
    /// Creates a new decoder with the default settings.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }

    fn prepare(mut stream: R) -> crate::Result<PngReader<Vec<u8>>> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data)?;
        PngReader::new(data).map_err(decoding_error)
    }
}

fn decoding_error(message: &str) -> Error {
    Error::DecodingError(message.to_string())
}

/// Turns the samples of an image into pixels.
fn create_image<P: Pixel>(
    reader: &PngReader<Vec<u8>>,
    (width, height): (u32, u32),
    samples: Vec<u8>,
) -> crate::Result<Image<P>> {
    let palette = reader.palette.as_deref().map(|palette| {
        // The transparency chunk may be shorter than the palette, the rest is opaque
        let alpha = reader.transparency.as_deref().unwrap_or_default();
        let alpha = alpha.iter().copied().chain(std::iter::repeat(255));

        let colors = palette.chunks_exact(3).zip(alpha).map(|(color, a)| {
            let (r, g, b) = (color[0], color[1], color[2]);
            P::Color::from_dynamic(if reader.transparency.is_some() {
                Dynamic::Rgba(Rgba::new(r, g, b, a))
            } else {
                Dynamic::Rgb(Rgb::new(r, g, b))
            })
        });
        colors.collect::<Arc<[_]>>()
    });

    let color_type = match reader.header.color {
        Color::Luma => ColorType::Luma,
        Color::LumaA => ColorType::LumaA,
        Color::Rgb => ColorType::Rgb,
        Color::Rgba => ColorType::Rgba,
        Color::Indexed => ColorType::PaletteRgb,
    };
    // True color images can suggest a palette, but their samples are not indices
    let data = match palette.as_deref() {
        Some(palette) if color_type.is_paletted() => pixels_from_indices(palette, &samples)?,
        _ if color_type.is_paletted() || P::COLOR_TYPE.is_paletted() => {
            return Err(Error::UnsupportedColorType)
        }
        _ => pixels_from_vec(color_type, reader.header.depth, samples)?,
    };
    Image::from_decoded(width, height, data, ImageFormat::Png, palette)
}

impl<P: Pixel, R: Read> Decoder<P, R> for PngDecoder<P, R> {
    type Sequence = ApngFrameIterator<P, R>;

    fn decode(&mut self, stream: R) -> crate::Result<Image<P>> {
        let mut reader = Self::prepare(stream)?;
        let samples = reader.read_image().map_err(decoding_error)?;
        let dimensions = (reader.header.width, reader.header.height);
        create_image(&reader, dimensions, samples)
    }

    fn decode_sequence(&mut self, stream: R) -> crate::Result<Self::Sequence> {
        Ok(ApngFrameIterator {
            seq: 0,
            reader: Self::prepare(stream)?,
            _marker: PhantomData,
        })
    }
}

impl<P: Pixel, R: Read> Default for PngDecoder<P, R> {
    fn default() -> Self {
        Self::new()
    }
}

pub struct ApngFrameIterator<P: Pixel, R: Read> {
    seq: u32,
    reader: PngReader<Vec<u8>>,
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> ApngFrameIterator<P, R> {
    fn next_frame(&mut self) -> crate::Result<Frame<P>> {
        if self.reader.animation.is_none() {
            let samples = self.reader.read_image().map_err(decoding_error)?;
            let dimensions = (self.reader.header.width, self.reader.header.height);
            return create_image(&self.reader, dimensions, samples).map(Frame::from_image);
        }

        let (control, samples) = self.reader.read_frame().map_err(decoding_error)?;
        let image = create_image(&self.reader, (control.width, control.height), samples)?;
        // The specification defines a denominator of 0 as 100
        let (numerator, denominator) = match control.delay {
            (numerator, 0) => (numerator, 100),
            delay => delay,
        };
        Ok(Frame::from_image(image)
            .with_offset(control.x, control.y)
            .with_delay(Duration::from_secs_f64(
                f64::from(numerator) / f64::from(denominator),
            ))
            .with_disposal(match control.dispose {
                1 => DisposalMethod::Background,
                2 => DisposalMethod::Previous,
                _ => DisposalMethod::None,
            }))
    }
}

impl<P: Pixel, R: Read> FrameIterator<P> for ApngFrameIterator<P, R> {
    fn len(&self) -> u32 {
        self.reader.animation.map_or(1, |(count, _)| count)
    }

    fn loop_count(&self) -> LoopCount {
        match self.reader.animation {
            Some((_, 0)) | None => LoopCount::Infinite,
            Some((_, count)) => LoopCount::Exactly(count),
        }
    }
}

impl<P: Pixel, R: Read> Iterator for ApngFrameIterator<P, R> {
    type Item = crate::Result<Frame<P>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.seq >= self.len() {
            return None;
        }
        self.seq += 1;

        let frame = self.next_frame();
        if frame.is_err() {
            // The decoder cannot recover from errors, so stop instead of failing forever
            self.seq = self.len();
        }
        Some(frame)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = (self.len() - self.seq) as usize;

        (remaining, Some(remaining))
    }
}
