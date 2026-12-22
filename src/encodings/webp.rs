use crate::{
    codec::webp::{self, Container, EncodedImage, FrameInfo, ImageParts},
    encode,
    encodings::color_bytes,
    pixel::pixels_from_vec,
    ColorType, Decoder, DisposalMethod, Encoder, Error, Frame, FrameIterator, Image, ImageFormat,
    ImageView, LoopCount, Pixel,
};
use std::{
    io::{Read, Write},
    marker::PhantomData,
    time::Duration,
};

/// Options for the WebP image encoder.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WebPEncoderOptions {
    /// Image quality to encode at. Larger values produce higher quality images at
    /// the expense of larger file sizes. Valid values are in the range [0, 100]. For lossless
    /// encoding, higher values will produce better compression at the expense of more computation
    /// and time.
    pub quality: f32,
    /// Whether to use lossless encoding.
    pub lossless: bool,
}

impl Default for WebPEncoderOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl WebPEncoderOptions {
    /// Creates a new WebP encoder that uses lossy encoding with a quality of 75.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            quality: 75.0,
            lossless: false,
        }
    }

    /// Sets the quality to encode at.
    #[must_use]
    pub const fn with_quality(mut self, quality: f32) -> Self {
        self.quality = quality;
        self
    }

    /// Sets whether to use lossless encoding.
    #[must_use]
    pub const fn with_lossless(mut self, lossless: bool) -> Self {
        self.lossless = lossless;
        self
    }
}

fn encoding_error(message: &str) -> Error {
    Error::EncodingError(message.to_string())
}

fn encode_image<P: Pixel>(
    options: WebPEncoderOptions,
    image: ImageView<'_, P>,
) -> crate::Result<EncodedImage> {
    let (width, height) = image.dimensions();
    if width.max(height) > webp::MAX_SIZE {
        return Err(encoding_error(
            "WebP images can be no larger than 16383x16383",
        ));
    }
    if !(0.0..=100.0).contains(&options.quality) {
        return Err(encoding_error("the quality has to be between 0 and 100"));
    }

    let encode = |bytes: &[u8], channels| {
        let WebPEncoderOptions { quality, lossless } = options;
        webp::encode_image(bytes, channels, width, height, quality, lossless)
    };
    Ok(match image.pixel(0, 0).color_type() {
        ColorType::Rgba | ColorType::PaletteRgba | ColorType::LumaA => {
            let to_bytes = |p: &P| p.as_rgba().as_bytes();
            encode(
                &color_bytes(image, to_bytes, |c| c.as_rgba().as_bytes())?,
                4,
            )
        }
        _ => {
            let to_bytes = |p: &P| p.as_rgb().as_bytes();
            encode(&color_bytes(image, to_bytes, |c| c.as_rgb().as_bytes())?, 3)
        }
    })
}

fn write_file(mut writer: impl Write, data: &[u8]) -> crate::Result<()> {
    if u32::try_from(data.len()).is_err() {
        return Err(encoding_error("WebP files can be no larger than 4 GiB"));
    }
    writer.write_all(data)?;
    Ok(())
}

/// An interface for encoding static WebP images.
///
/// # See Also
/// * [`WebPMuxEncoder`] for encoding WebP animations instead of just static images.
pub struct WebPStaticEncoder<P: Pixel, W: Write> {
    options: WebPEncoderOptions,
    writer: W,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> Encoder<P, W> for WebPStaticEncoder<P, W> {
    type Config = WebPEncoderOptions;

    fn new(
        dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        Ok(Self {
            options: metadata.config(),
            writer: dest,
            _marker: PhantomData,
        })
    }

    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        let image = encode_image(self.options, frame.image())?;
        write_file(&mut self.writer, &webp::write_image(&image))
    }

    // no-op
    fn finish(self) -> crate::Result<()> {
        Ok(())
    }
}

/// An interface for encoding WebP animations.
///
/// Nothing is written until [`finish`][Encoder::finish] is called, as the size of the file comes first.
///
/// # See Also
/// * [`WebPStaticEncoder`] for encoding static WebP images instead of animations.
pub struct WebPMuxEncoder<P: Pixel, W: Write> {
    options: WebPEncoderOptions,
    writer: W,
    size: (u32, u32),
    loop_count: u16,
    frames: Vec<(FrameInfo, EncodedImage)>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> Encoder<P, W> for WebPMuxEncoder<P, W> {
    type Config = WebPEncoderOptions;

    fn new(
        dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        let loop_count = metadata.sequence().map_or(0, |(_, l)| l.count_or_zero());
        let size = (metadata.width(), metadata.height());
        Ok(Self {
            options: metadata.config(),
            writer: dest,
            size,
            loop_count: loop_count.try_into().unwrap_or(u16::MAX),
            frames: Vec::new(),
            _marker: PhantomData,
        })
    }

    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        // Only even offsets can be stored
        let (x, y) = frame.offset();
        let (x, y) = (x & !1, y & !1);
        let (width, height) = frame.image().dimensions();
        let is_inside = |start: u32, len, size| start.checked_add(len).is_some_and(|e| e <= size);
        if !is_inside(x, width, self.size.0) || !is_inside(y, height, self.size.1) {
            return Err(encoding_error("the frame is outside of the animation"));
        }

        let image = encode_image(self.options, frame.image())?;
        let duration = frame.delay().as_ref().map_or(0, Duration::as_millis);
        let info = FrameInfo {
            x,
            y,
            duration: duration.try_into().unwrap_or(u32::MAX),
            is_disposed: !matches!(frame.disposal(), Some(DisposalMethod::None)),
        };
        self.frames.push((info, image));
        Ok(())
    }

    fn finish(self) -> crate::Result<()> {
        if self.frames.is_empty() {
            return Err(Error::EmptyImageError);
        }
        let data = webp::write_animation(self.size, self.loop_count, self.frames.iter());
        write_file(self.writer, &data)
    }
}

fn decoding_error(message: &str) -> Error {
    Error::DecodingError(message.to_string())
}

/// Decodes the image that is found in the given parts of a file.
fn decode_image<P: Pixel>(data: &[u8], parts: &ImageParts) -> crate::Result<Image<P>> {
    let image = webp::decode_image(data, parts).map_err(decoding_error)?;
    let color_type = if image.has_alpha {
        ColorType::Rgba
    } else {
        ColorType::Rgb
    };
    let pixels = pixels_from_vec(color_type, 8, image.data)?;
    Image::from_decoded(image.width, image.height, pixels, ImageFormat::WebP, None)
}

/// An interface for decoding WebP images and animations.
pub struct WebPDecoder<P: Pixel, R: Read> {
    _marker: PhantomData<(P, R)>,
}

impl<P: Pixel, R: Read> WebPDecoder<P, R> {
    /// Create a new decoder that decodes into the given pixel type.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            _marker: PhantomData,
        }
    }
}

impl<P: Pixel, R: Read> Default for WebPDecoder<P, R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P: Pixel, R: Read> Decoder<P, R> for WebPDecoder<P, R> {
    type Sequence = WebPSequenceDecoder<P>;

    fn decode(&mut self, mut stream: R) -> crate::Result<Image<P>> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data)?;
        let container = Container::new(&data).map_err(decoding_error)?;
        let (_, parts) = container.frames.first().ok_or(Error::EmptyImageError)?;
        decode_image(&data, parts)
    }

    fn decode_sequence(&mut self, mut stream: R) -> crate::Result<Self::Sequence> {
        let mut data = Vec::new();
        stream.read_to_end(&mut data)?;
        let container = Container::new(&data).map_err(decoding_error)?;

        Ok(WebPSequenceDecoder {
            _marker: PhantomData,
            loop_count: container.loop_count,
            frames: container.frames,
            next_frame: 0,
            data,
        })
    }
}

/// Decodes the frames of a WebP animation one at a time.
pub struct WebPSequenceDecoder<P: Pixel> {
    _marker: PhantomData<P>,
    data: Vec<u8>,
    loop_count: u16,
    frames: Vec<(FrameInfo, ImageParts)>,
    next_frame: usize,
}

impl<P: Pixel> FrameIterator<P> for WebPSequenceDecoder<P> {
    fn len(&self) -> u32 {
        self.frames.len() as u32
    }

    fn loop_count(&self) -> LoopCount {
        match self.loop_count {
            0 => LoopCount::Infinite,
            n => LoopCount::Exactly(n.into()),
        }
    }
}

impl<P: Pixel> Iterator for WebPSequenceDecoder<P> {
    type Item = crate::Result<Frame<P>>;

    fn next(&mut self) -> Option<Self::Item> {
        let (info, parts) = self.frames.get(self.next_frame)?;
        self.next_frame += 1;
        Some(decode_image(&self.data, parts).map(|image| {
            Frame::from_image(image)
                .with_offset(info.x, info.y)
                .with_delay(Duration::from_millis(info.duration.into()))
                .with_disposal(if info.is_disposed {
                    DisposalMethod::Background
                } else {
                    DisposalMethod::None
                })
        }))
    }
}
