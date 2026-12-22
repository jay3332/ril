use crate::{
    codec::gif::{write_frame, write_header, GifFrame, GifReader, TRAILER},
    encode,
    encodings::{dimension_to_u16, ColorType},
    palette::MAX_PALETTE_LEN,
    pixel::pixels_from_indices,
    quantize::{index_colors, quantize_with_speed},
    Decoder, DisposalMethod, Dynamic, Encoder, Error, Frame, FrameIterator, Image, ImageFormat,
    ImageView, LoopCount, Pixel, Rgba,
};
use std::{
    io::{Read, Write},
    marker::PhantomData,
    time::Duration,
};

/// Options for encoding GIFs.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct GifEncoderOptions {
    speed: u8,
}

impl Default for GifEncoderOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl GifEncoderOptions {
    /// Creates a new encoder with default settings.
    #[must_use]
    pub const fn new() -> Self {
        Self { speed: 10 }
    }

    /// Sets the speed of the encoder. Higher speeds come at the cost of lower image quality.
    /// Must be between 1 and 30.
    ///
    /// # Panics
    /// * Speed is not between 1 and 30.
    #[must_use]
    pub const fn with_speed(mut self, speed: u8) -> Self {
        debug_assert!(speed > 0 && speed <= 30, "speed must be between 1 and 30");

        self.speed = speed;
        self
    }
}

/// The colors of a frame, and which one of them each pixel has.
struct Colors {
    palette: Vec<[u8; 3]>,
    transparent: Option<u8>,
    indices: Vec<u8>,
}

impl Colors {
    /// Uses the exact colors if they fit in a palette, or finds similar ones otherwise.
    fn new(len: usize, get: impl Fn(usize) -> [u8; 4], speed: u8) -> Self {
        // Colors of a GIF are either fully transparent or fully opaque
        let get = |i| match get(i) {
            color @ [_, _, _, 0] => color,
            [r, g, b, _] => [r, g, b, 255],
        };
        let exact = index_colors(
            (0..len).map(|i| u32::from_be_bytes(get(i))),
            MAX_PALETTE_LEN,
        );
        let (colors, mut indices) = exact.map_or_else(
            || quantize_with_speed(len, get, MAX_PALETTE_LEN, speed),
            |(colors, indices)| (colors.into_iter().map(u32::to_be_bytes).collect(), indices),
        );

        // There can only be a single transparent color
        let mut transparent_colors = (0..colors.len()).filter(|&i| colors[i][3] == 0);
        let transparent = transparent_colors.next().map(|i| i as u8);
        if let (Some(transparent), Some(_)) = (transparent, transparent_colors.next()) {
            for index in &mut indices {
                if colors[*index as usize][3] == 0 {
                    *index = transparent;
                }
            }
        }
        Self {
            palette: colors.into_iter().map(|[r, g, b, _]| [r, g, b]).collect(),
            transparent,
            indices,
        }
    }

    /// Uses the palette of the image.
    ///
    /// The color table is truncated to the highest index the frame actually references, so an
    /// image that only uses a handful of a 256-entry palette writes a handful of entries. GIF
    /// color tables are RGB triples, so palette colors are normalized to RGB.
    fn from_palette<P: Pixel>(image: ImageView<'_, P>) -> Self {
        let palette = image.palette().expect("paletted image without palette?");
        let indices = image.bytes().into_owned();
        let extent = indices.iter().copied().max().map_or(0, usize::from) + 1;
        let palette = &palette[..extent.min(palette.len())];

        Self {
            // TODO: flatten all transparent pixels to the same color
            transparent: palette
                .iter()
                .position(|color| color.as_rgba().a == 0)
                .map(|i| i as u8),
            palette: palette
                .iter()
                .map(|color| {
                    let color = color.as_rgb();
                    [color.r, color.g, color.b]
                })
                .collect(),
            indices,
        }
    }
}

/// An encoder for GIF images.
pub struct GifEncoder<P: Pixel, W: Write> {
    options: GifEncoderOptions,
    /// This is `None` after the end of the file was written.
    writer: Option<W>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> GifEncoder<P, W> {
    fn find_colors(&self, image: ImageView<'_, P>) -> crate::Result<Colors> {
        let speed = self.options.speed;
        let data = image.data();

        Ok(match (image.pixel(0, 0).color_type(), P::BIT_DEPTH) {
            (ColorType::Rgb, 8) => {
                let bytes = image.bytes();
                let get = |i: usize| match bytes[i * 3..i * 3 + 3] {
                    [r, g, b] => [r, g, b, 255],
                    _ => unreachable!(),
                };
                Colors::new(bytes.len() / 3, get, speed)
            }
            (ColorType::PaletteRgb | ColorType::PaletteRgba, 8) => Colors::from_palette(image),
            (ColorType::Rgba, 8) | (ColorType::Luma | ColorType::LumaA, 1 | 8) => {
                let get = |i: usize| {
                    let color = Rgba::from(Dynamic::from_pixel(data[i]).unwrap());
                    [color.r, color.g, color.b, color.a]
                };
                Colors::new(data.len(), get, speed)
            }
            _ => return Err(Error::UnsupportedColorType),
        })
    }

    fn write_end(&mut self) -> crate::Result<()> {
        if let Some(mut writer) = self.writer.take() {
            writer.write_all(&[TRAILER])?;
            writer.flush()?;
        }
        Ok(())
    }
}

impl<P: Pixel, W: Write> Encoder<P, W> for GifEncoder<P, W> {
    type Config = GifEncoderOptions;

    fn new(
        mut dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        let width = dimension_to_u16(metadata.width(), "GIF")?;
        let height = dimension_to_u16(metadata.height(), "GIF")?;
        let repeat = metadata
            .sequence()
            .and_then(|(_, loop_count)| match loop_count {
                // This would mean that it is repeated forever
                LoopCount::Exactly(0) => None,
                LoopCount::Exactly(n) => Some(n.try_into().unwrap_or(u16::MAX)),
                LoopCount::Infinite => Some(0),
            });
        let mut header = Vec::new();
        write_header(&mut header, width, height, repeat);
        dest.write_all(&header)?;

        Ok(Self {
            options: metadata.config(),
            writer: Some(dest),
            _marker: PhantomData,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        let image = frame.image();
        let width = dimension_to_u16(image.width(), "GIF")?;
        let height = dimension_to_u16(image.height(), "GIF")?;
        if width == 0 || height == 0 {
            return Err(Error::EmptyImageError);
        }

        let colors = self.find_colors(image)?;
        let (x, y) = frame.offset();
        let mut out = Vec::new();
        write_frame(
            &mut out,
            &GifFrame {
                left: dimension_to_u16(x, "GIF")?,
                top: dimension_to_u16(y, "GIF")?,
                width,
                height,
                delay: frame
                    .delay()
                    .map_or(0, |delay| (delay.as_millis() as f64 / 10.).round() as u16),
                disposal: match frame.disposal() {
                    None => 0,
                    Some(DisposalMethod::None) => 1,
                    Some(DisposalMethod::Background) => 2,
                    Some(DisposalMethod::Previous) => 3,
                },
                transparent: colors.transparent,
                palette: colors.palette,
                indices: colors.indices,
            },
        );
        if let Some(writer) = &mut self.writer {
            writer.write_all(&out)?;
        }
        Ok(())
    }

    fn finish(mut self) -> crate::Result<()> {
        self.write_end()
    }
}

impl<P: Pixel, W: Write> Drop for GifEncoder<P, W> {
    /// Makes sure that the file is valid even if [`Encoder::finish`] was not called.
    fn drop(&mut self) {
        let _ = self.write_end();
    }
}

/// A decoder for GIF images.
pub struct GifDecoder<P: Pixel, R: Read> {
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> GifDecoder<P, R> {
    /// Creates a new decoder that decodes from the given reader.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

impl<P: Pixel, R: Read> Default for GifDecoder<P, R> {
    fn default() -> Self {
        Self::new()
    }
}

fn decoding_error(message: &str) -> Error {
    Error::DecodingError(message.to_string())
}

fn create_reader(mut stream: impl Read) -> crate::Result<GifReader> {
    let mut data = Vec::new();
    stream.read_to_end(&mut data)?;
    GifReader::new(data).map_err(decoding_error)
}

fn create_image<P: Pixel>(frame: &GifFrame) -> crate::Result<Image<P>> {
    let palette = frame
        .palette
        .iter()
        .enumerate()
        .map(|(i, &[r, g, b])| {
            let a = if frame.transparent.map(usize::from) == Some(i) {
                0
            } else {
                255
            };
            P::Color::from_dynamic(Dynamic::Rgba(Rgba { r, g, b, a }))
        })
        .collect::<Vec<_>>();
    let data = pixels_from_indices(&palette, &frame.indices)?;
    let palette = P::COLOR_TYPE.is_paletted().then(|| palette.into());

    Image::from_decoded(
        u32::from(frame.width),
        u32::from(frame.height),
        data,
        ImageFormat::Gif,
        palette,
    )
}

impl<P: Pixel, R: Read> Decoder<P, R> for GifDecoder<P, R> {
    type Sequence = GifFrameIterator<P, R>;

    fn decode(&mut self, stream: R) -> crate::Result<Image<P>> {
        let frame = create_reader(stream)?
            .read_frame()
            .map_err(decoding_error)?;
        create_image(&frame.ok_or(Error::EmptyImageError)?)
    }

    fn decode_sequence(&mut self, stream: R) -> crate::Result<Self::Sequence> {
        Ok(GifFrameIterator {
            reader: create_reader(stream)?,
            has_failed: false,
            _marker: PhantomData,
        })
    }
}

pub struct GifFrameIterator<P: Pixel, R: Read> {
    reader: GifReader,
    has_failed: bool,
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> FrameIterator<P> for GifFrameIterator<P, R> {
    fn len(&self) -> u32 {
        // TODO: the format does not store this, so all frames would have to be skipped through first
        0
    }

    fn loop_count(&self) -> LoopCount {
        match self.reader.repeat {
            Some(0) => LoopCount::Infinite,
            Some(n) => LoopCount::Exactly(u32::from(n)),
            // Without a loop extension, the animation is only played once
            None => LoopCount::Exactly(1),
        }
    }
}

impl<P: Pixel, R: Read> Iterator for GifFrameIterator<P, R> {
    type Item = crate::Result<Frame<P>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.has_failed {
            return None;
        }
        let frame = self.reader.read_frame().transpose()?;
        let result = frame.map_err(decoding_error).and_then(|frame| {
            let image = create_image(&frame)?;
            Ok(Frame::from_image(image)
                .with_offset(u32::from(frame.left), u32::from(frame.top))
                .with_delay(Duration::from_millis(u64::from(frame.delay) * 10))
                .with_disposal(match frame.disposal {
                    2 => DisposalMethod::Background,
                    3 => DisposalMethod::Previous,
                    _ => DisposalMethod::None,
                }))
        });
        // The position of the next frame is unknown after an error
        self.has_failed = result.is_err();
        Some(result)
    }
}
