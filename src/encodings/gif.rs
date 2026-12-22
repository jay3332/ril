use crate::{
    encode, encodings::ColorType, pixel::assume_pixel_from_palette, Decoder, DisposalMethod,
    Dynamic, Encoder, Error, Frame, FrameIterator, Image, ImageFormat, LoopCount, OverlayMode,
    Pixel, Rgba,
};
use std::{
    io::{Read, Write},
    marker::PhantomData,
    num::NonZeroU32,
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

/// A GIF encoder interface over [`gif::Encoder`].
pub struct GifEncoder<P: Pixel, W: Write> {
    options: GifEncoderOptions,
    encoder: gif::Encoder<W>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> GifEncoder<P, W> {
    /// Returns `(indices, palette_bytes)` for a paletted frame.
    ///
    /// The color table is truncated to the highest index the frame actually references, so an
    /// image that only uses a handful of a 256-entry palette writes a handful of entries. GIF
    /// color tables are RGB triples, so palette colors are normalized to RGB.
    fn palette_frame_parts(image: &Image<P>) -> (Vec<u8>, Vec<u8>) {
        let palette = image.palette().expect("paletted image without palette?");
        let indices: Vec<u8> = image.data.iter().flat_map(P::as_bytes).collect();

        let extent = indices.iter().copied().max().map_or(0, usize::from) + 1;
        let palette = &palette[..extent.min(palette.len())];

        (
            indices,
            palette.iter().flat_map(|p| p.as_rgb().as_bytes()).collect(),
        )
    }

    #[allow(clippy::cast_lossless)]
    fn build_frame<'a>(&self, image: &Image<P>) -> crate::Result<gif::Frame<'a>> {
        macro_rules! data {
            ($t:ty) => {{
                image
                    .data
                    .iter()
                    .flat_map(|p| <$t>::from(Dynamic::from_pixel(*p).unwrap()).as_bytes())
                    .collect::<Vec<_>>()
            }};
            () => {{
                image
                    .data
                    .iter()
                    .flat_map(|p| p.as_bytes())
                    .collect::<Vec<_>>()
            }};
        }

        macro_rules! rgb {
            ($data:expr) => {{
                let pixels = $data;

                gif::Frame::from_rgb_speed(
                    image.width() as u16,
                    image.height() as u16,
                    &pixels,
                    self.options.speed as i32,
                )
            }};
        }

        macro_rules! rgba {
            ($data:expr) => {{
                let mut pixels = $data;

                gif::Frame::from_rgba_speed(
                    image.width() as u16,
                    image.height() as u16,
                    &mut pixels,
                    self.options.speed as i32,
                )
            }};
        }

        Ok(match (image.data[0].color_type(), P::BIT_DEPTH) {
            (ColorType::Rgb, 8) => rgb!(data!()),
            (ColorType::Rgba, 8) => rgba!(data!()),
            (ColorType::Luma, 1 | 8) => rgb!(data!(crate::Rgb)),
            (ColorType::LumaA, 1 | 8) => rgba!(data!(Rgba)),
            (ColorType::PaletteRgb, 8) => {
                let (indices, palette) = Self::palette_frame_parts(image);
                gif::Frame::from_palette_pixels(
                    image.width() as u16,
                    image.height() as u16,
                    indices,
                    palette,
                    None,
                )
            }
            (ColorType::PaletteRgba, 8) => {
                // TODO: flatten all transparent pixels to the same color
                let transparent_index = image
                    .palette()
                    .expect("paletted image without palette?")
                    .iter()
                    .position(|p| p.as_rgba().a == 0)
                    .map(|i| i as u8);

                let (indices, palette) = Self::palette_frame_parts(image);
                gif::Frame::from_palette_pixels(
                    image.width() as u16,
                    image.height() as u16,
                    indices,
                    palette,
                    transparent_index,
                )
            }
            _ => return Err(Error::UnsupportedColorType),
        })
    }
}

impl<P: Pixel, W: Write> Encoder<P, W> for GifEncoder<P, W> {
    type Config = GifEncoderOptions;

    fn new(
        dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        let mut encoder =
            gif::Encoder::new(dest, metadata.width() as u16, metadata.height() as u16, &[])?;

        if let Some((_, loop_count)) = metadata.sequence() {
            encoder.set_repeat(match loop_count {
                LoopCount::Exactly(n) => gif::Repeat::Finite(n as u16),
                LoopCount::Infinite => gif::Repeat::Infinite,
            })?;
        }

        Ok(Self {
            options: metadata.config(),
            encoder,
            _marker: PhantomData,
        })
    }

    #[allow(clippy::cast_precision_loss)]
    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        let mut out = self.build_frame(frame.image())?;

        if let Some(delay) = frame.delay() {
            out.delay = (delay.as_millis() as f64 / 10.).round() as u16;
        }
        if let Some(disposal) = frame.disposal() {
            out.dispose = match disposal {
                DisposalMethod::None => gif::DisposalMethod::Keep,
                DisposalMethod::Background => gif::DisposalMethod::Background,
                DisposalMethod::Previous => gif::DisposalMethod::Previous,
            };
        }

        self.encoder.write_frame(&out)?;
        Ok(())
    }

    // no-op
    fn finish(self) -> crate::Result<()> {
        Ok(())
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

fn read_frame<P: Pixel, R: Read>(
    decoder: &mut gif::Decoder<R>,
) -> Option<crate::Result<(&gif::Frame<'_>, Image<P>)>> {
    let global_palette = decoder.global_palette().map(ToOwned::to_owned);
    let frame = match decoder.read_next_frame() {
        Ok(Some(frame)) => frame,
        Ok(None) => return None,
        Err(e) => return Some(Err(e.into())),
    };
    let raw_palette = match frame.palette {
        Some(ref palette) => palette,
        None => match global_palette {
            Some(ref palette) => palette,
            None => return Some(Err(Error::DecodingError("missing palette".to_string()))),
        },
    };
    let transparent_index = frame.transparent.map(|i| i as usize);

    let palette = raw_palette
        .chunks_exact(3)
        .enumerate()
        .map(|(i, p)| {
            P::Color::from_dynamic(Dynamic::Rgba(Rgba {
                r: p[0],
                g: p[1],
                b: p[2],
                a: if Some(i) == transparent_index { 0 } else { 255 },
            }))
        })
        .collect::<Vec<_>>();

    let data = match frame
        .buffer
        .iter()
        .map(|&i| assume_pixel_from_palette(&palette, i))
        .collect::<crate::Result<Vec<_>>>()
    {
        Ok(data) => data,
        Err(e) => return Some(Err(e)),
    };

    #[allow(clippy::cast_lossless)]
    let width = frame.width as u32;
    #[allow(clippy::cast_lossless)]
    let height = frame.height as u32;

    Some(Ok((
        frame,
        Image {
            width: NonZeroU32::new(width).unwrap(),
            height: NonZeroU32::new(height).unwrap(),
            data,
            format: ImageFormat::Gif,
            overlay: OverlayMode::default(),
            palette: P::COLOR_TYPE.is_paletted().then(|| palette.into()),
        },
    )))
}

impl<P: Pixel, R: Read> Decoder<P, R> for GifDecoder<P, R> {
    type Sequence = GifFrameIterator<P, R>;

    #[allow(clippy::cast_lossless)]
    fn decode(&mut self, stream: R) -> crate::Result<Image<P>> {
        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::Indexed);
        let mut decoder = decoder.read_info(stream)?;

        Ok(read_frame(&mut decoder)
            .unwrap_or(Err(Error::EmptyImageError))?
            .1)
    }

    fn decode_sequence(&mut self, stream: R) -> crate::Result<Self::Sequence> {
        let mut decoder = gif::DecodeOptions::new();
        decoder.set_color_output(gif::ColorOutput::Indexed);

        Ok(GifFrameIterator {
            decoder: decoder.read_info(stream)?,
            _marker: PhantomData,
        })
    }
}

pub struct GifFrameIterator<P: Pixel, R: Read> {
    decoder: gif::Decoder<R>,
    _marker: PhantomData<P>,
}

impl<P: Pixel, R: Read> FrameIterator<P> for GifFrameIterator<P, R> {
    fn len(&self) -> u32 {
        // TODO: Decoder also appears to not provide us with this either
        0
    }

    fn loop_count(&self) -> LoopCount {
        // TODO: Currently the decoder does not provide us with this info
        LoopCount::Infinite
    }
}

impl<P: Pixel, R: Read> Iterator for GifFrameIterator<P, R> {
    type Item = crate::Result<Frame<P>>;

    #[allow(clippy::cast_lossless)]
    fn next(&mut self) -> Option<Self::Item> {
        let (frame, image) = match read_frame(&mut self.decoder)? {
            Ok(image) => image,
            Err(e) => return Some(Err(e)),
        };

        Some(Ok(Frame::from_image(image)
            .with_delay(Duration::from_millis(frame.delay as u64 * 10))
            .with_disposal(match frame.dispose {
                gif::DisposalMethod::Keep | gif::DisposalMethod::Any => DisposalMethod::None,
                gif::DisposalMethod::Background => DisposalMethod::Background,
                gif::DisposalMethod::Previous => DisposalMethod::Previous,
            })))
    }
}
