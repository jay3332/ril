use crate::{
    encode, encodings::color_bytes, pixel::pixels_from_bytes, ColorType, Decoder, DisposalMethod,
    Encoder, Error, Frame, FrameIterator, Image, ImageFormat, ImageView, LoopCount, Pixel,
};
use libwebp_sys as libwebp;
use std::{
    io::{Read, Write},
    marker::PhantomData,
    ptr::{addr_of, addr_of_mut},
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

/// Owns a [`libwebp::WebPPicture`], freeing its buffers when dropped.
struct Picture(libwebp::WebPPicture);

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: the picture is either zeroed or was allocated by libwebp
        unsafe { libwebp::WebPPictureFree(addr_of_mut!(self.0)) }
    }
}

/// Owns encoded data that was written to memory by libwebp.
struct EncodedData(libwebp::WebPMemoryWriter);

impl EncodedData {
    fn as_slice(&self) -> &[u8] {
        if self.0.mem.is_null() {
            return &[];
        }
        // SAFETY: libwebp guarantees that `mem` holds `size` initialized bytes
        unsafe { std::slice::from_raw_parts(self.0.mem, self.0.size) }
    }
}

impl Drop for EncodedData {
    fn drop(&mut self) {
        // SAFETY: the writer was initialized by libwebp
        unsafe { libwebp::WebPMemoryWriterClear(addr_of_mut!(self.0)) }
    }
}

#[allow(clippy::cast_lossless, clippy::cast_possible_wrap)]
fn encode_image<P: Pixel>(
    options: &WebPEncoderOptions,
    image: ImageView<'_, P>,
) -> crate::Result<EncodedData> {
    let encoding_error = |message: &str| Err(Error::EncodingError(message.to_string()));

    unsafe {
        let mut picture = Picture(std::mem::zeroed());
        let picture = addr_of_mut!(picture.0);
        (*picture).width = image.width() as _;
        (*picture).height = image.height() as _;
        (*picture).use_argb = 1;

        if libwebp::WebPPictureAlloc(picture) == 0 {
            return encoding_error("WebP memory error");
        }

        let mut writer = EncodedData(std::mem::zeroed());
        libwebp::WebPMemoryWriterInit(addr_of_mut!(writer.0));

        (*picture).writer = Some(write_to_memory);
        (*picture).custom_ptr = addr_of_mut!(writer.0).cast();

        // SAFETY: images and views always have exactly `width * height` pixels, so the buffers passed below
        // are as large as libwebp expects them to be.
        let imported = match image.pixel(0, 0).color_type() {
            ColorType::Rgba | ColorType::PaletteRgba | ColorType::LumaA => {
                let bytes = color_bytes(
                    image,
                    |p| p.as_rgba().as_bytes(),
                    |c| c.as_rgba().as_bytes(),
                )?;
                libwebp::WebPPictureImportRGBA(picture, bytes.as_ptr(), (image.width() * 4) as _)
            }
            _ => {
                let bytes =
                    color_bytes(image, |p| p.as_rgb().as_bytes(), |c| c.as_rgb().as_bytes())?;
                libwebp::WebPPictureImportRGB(picture, bytes.as_ptr(), (image.width() * 3) as _)
            }
        };
        if imported == 0 {
            return encoding_error("WebP encoding error");
        }

        let mut config = std::mem::zeroed::<libwebp::WebPConfig>();
        if libwebp::WebPConfigInit(addr_of_mut!(config)) == 0 {
            return encoding_error("WebP version error");
        }

        config.lossless = options.lossless as _;
        config.quality = options.quality;

        if libwebp::WebPEncode(addr_of!(config), picture) == 0 {
            return encoding_error("WebP encoding error");
        }

        Ok(writer)
    }
}

extern "C" fn write_to_memory(
    data: *const u8,
    size: usize,
    picture: *const libwebp::WebPPicture,
) -> std::ffi::c_int {
    unsafe { libwebp::WebPMemoryWrite(data, size, picture) }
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
        let data = encode_image(&self.options, frame.image())?;
        self.writer.write_all(data.as_slice())?;
        Ok(())
    }

    // no-op
    fn finish(self) -> crate::Result<()> {
        Ok(())
    }
}

/// An interface for encoding WebP animations.
///
/// # See Also
/// * [`WebPStaticEncoder`] for encoding static WebP images instead of animations.
pub struct WebPMuxEncoder<P: Pixel, W: Write> {
    options: WebPEncoderOptions,
    writer: W,
    mux: *mut libwebp::WebPMux,
    _marker: PhantomData<P>,
}

impl<P: Pixel, W: Write> Drop for WebPMuxEncoder<P, W> {
    fn drop(&mut self) {
        // SAFETY: the mux is owned by this encoder and is not freed anywhere else
        unsafe { libwebp::WebPMuxDelete(self.mux) }
    }
}

fn check_mux(error: libwebp::WebPMuxError) -> crate::Result<()> {
    Err(match error {
        libwebp::WEBP_MUX_OK => return Ok(()),
        libwebp::WEBP_MUX_NOT_FOUND => Error::EmptyImageError,
        libwebp::WEBP_MUX_INVALID_ARGUMENT => {
            Error::EncodingError("WebP mux invalid argument".to_string())
        }
        libwebp::WEBP_MUX_BAD_DATA => Error::EncodingError("WebP mux bad data".to_string()),
        libwebp::WEBP_MUX_MEMORY_ERROR => Error::EncodingError("WebP mux memory error".to_string()),
        libwebp::WEBP_MUX_NOT_ENOUGH_DATA => {
            Error::EncodingError("WebP mux not enough data".to_string())
        }
        _ => Error::EncodingError(format!("WebP mux error {error}")),
    })
}

#[allow(clippy::cast_lossless, clippy::cast_possible_wrap)]
impl<P: Pixel, W: Write> Encoder<P, W> for WebPMuxEncoder<P, W> {
    type Config = WebPEncoderOptions;

    fn new(
        dest: W,
        metadata: impl encode::HasEncoderMetadata<Self::Config, P>,
    ) -> crate::Result<Self> {
        let mux = unsafe { libwebp::WebPMuxNew() };
        if mux.is_null() {
            return Err(Error::EncodingError("WebP memory error".to_string()));
        }
        // Constructed early so that the mux is freed if anything below fails
        let loop_count = metadata.sequence().map_or(0, |(_, l)| l.count_or_zero());
        let (width, height) = (metadata.width(), metadata.height());
        let encoder = Self {
            options: metadata.config(),
            writer: dest,
            mux,
            _marker: PhantomData,
        };

        let params = libwebp::WebPMuxAnimParams {
            bgcolor: 0,
            loop_count: loop_count as _,
        };
        unsafe {
            check_mux(libwebp::WebPMuxSetCanvasSize(mux, width as _, height as _))?;
            check_mux(libwebp::WebPMuxSetAnimationParams(mux, addr_of!(params)))?;
        }
        Ok(encoder)
    }

    fn add_frame(&mut self, frame: &impl encode::FrameLike<P>) -> crate::Result<()> {
        let data = encode_image(&self.options, frame.image())?;
        let (x, y) = frame.offset();

        let frame_info = libwebp::WebPMuxFrameInfo {
            bitstream: libwebp::WebPData {
                bytes: data.0.mem,
                size: data.0.size,
            },
            x_offset: x as _,
            y_offset: y as _,
            duration: frame.delay().as_ref().map_or(0, Duration::as_millis) as _,
            id: libwebp::WEBP_CHUNK_ANMF,
            dispose_method: match frame.disposal() {
                Some(DisposalMethod::None) => libwebp::WEBP_MUX_DISPOSE_NONE,
                _ => libwebp::WEBP_MUX_DISPOSE_BACKGROUND,
            },
            ..unsafe { std::mem::zeroed() } // TODO: blend method could be configurable
        };

        // SAFETY: the mux makes its own copy of the frame, so `data` does not have to outlive this
        check_mux(unsafe { libwebp::WebPMuxPushFrame(self.mux, addr_of!(frame_info), 1) })
    }

    fn finish(mut self) -> crate::Result<()> {
        let mut image = unsafe { std::mem::zeroed::<libwebp::WebPData>() };
        check_mux(unsafe { libwebp::WebPMuxAssemble(self.mux, addr_of_mut!(image)) })?;

        // SAFETY: assembling succeeded, so `image` holds `size` initialized bytes
        let result = self
            .writer
            .write_all(unsafe { std::slice::from_raw_parts(image.bytes, image.size) });
        unsafe { libwebp::WebPDataClear(addr_of_mut!(image)) };
        result?;
        Ok(())
    }
}

/// Decodes a single WebP bitstream.
fn decode_image<P: Pixel>(data: &[u8]) -> crate::Result<Image<P>> {
    use crate::codec::webp::{decode_image, Container};
    let container = Container::new(data).map_err(|e| Error::DecodingError(e.to_string()))?;
    if true {
        let image = decode_image(data, &container.frames[0].parts)
            .map_err(|e| Error::DecodingError(e.to_string()))?;
        let color_type = if image.has_alpha {
            ColorType::Rgba
        } else {
            ColorType::Rgb
        };
        let pixels = crate::pixel::pixels_from_vec(color_type, 8, image.data)?;
        return Image::from_decoded(image.width, image.height, pixels, ImageFormat::WebP, None);
    }
    let (mut width, mut height) = (0, 0);

    // SAFETY: on success, libwebp returns a buffer of `width * height` RGBA pixels, which has to be
    // freed by us.
    let pixels = unsafe {
        let out_ptr = libwebp::WebPDecodeRGBA(
            data.as_ptr(),
            data.len() as _,
            addr_of_mut!(width),
            addr_of_mut!(height),
        );
        if out_ptr.is_null() {
            return Err(Error::DecodingError("WebP decoding failed".to_string()));
        }

        let bytes = std::slice::from_raw_parts(out_ptr, width as usize * height as usize * 4);
        let pixels = pixels_from_bytes(ColorType::Rgba, 8, 4, bytes);

        libwebp::WebPFree(out_ptr.cast());
        pixels?
    };

    Image::from_decoded(width as _, height as _, pixels, ImageFormat::WebP, None)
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
        decode_image(&data)
    }

    fn decode_sequence(&mut self, mut stream: R) -> crate::Result<Self::Sequence> {
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes)?;

        let data = libwebp::WebPData {
            bytes: bytes.as_ptr(),
            size: bytes.len() as _,
        };
        // SAFETY: `data` points to `bytes`, which is kept alive for as long as the demuxer is
        let demuxer = unsafe { libwebp::WebPDemux(addr_of!(data)) };
        if demuxer.is_null() {
            return Err(Error::DecodingError("WebP decoding failed".to_string()));
        }

        Ok(WebPSequenceDecoder {
            _marker: PhantomData,
            demuxer,
            next_frame: 1,
            _bytes: bytes,
        })
    }
}

pub struct WebPSequenceDecoder<P: Pixel> {
    _marker: PhantomData<P>,
    demuxer: *mut libwebp::WebPDemuxer,
    /// The number of the next frame to decode, starting from 1.
    next_frame: std::ffi::c_int,
    /// The demuxer holds pointers into this buffer, so it must not be modified or dropped before
    /// the demuxer is.
    _bytes: Vec<u8>,
}

impl<P: Pixel> FrameIterator<P> for WebPSequenceDecoder<P> {
    fn len(&self) -> u32 {
        unsafe { libwebp::WebPDemuxGetI(self.demuxer, libwebp::WEBP_FF_FRAME_COUNT) as _ }
    }

    fn loop_count(&self) -> LoopCount {
        match unsafe { libwebp::WebPDemuxGetI(self.demuxer, libwebp::WEBP_FF_LOOP_COUNT) as _ } {
            0 => LoopCount::Infinite,
            n => LoopCount::Exactly(n),
        }
    }
}

impl<P: Pixel> Iterator for WebPSequenceDecoder<P> {
    type Item = crate::Result<Frame<P>>;

    #[allow(clippy::cast_sign_loss)]
    fn next(&mut self) -> Option<Self::Item> {
        // SAFETY: the demuxer and the bytes it points to are both alive for as long as `self` is,
        // and `iter` is only read from if libwebp reports that it found the frame.
        unsafe {
            let mut iter = std::mem::zeroed::<libwebp::WebPIterator>();
            if libwebp::WebPDemuxGetFrame(self.demuxer, self.next_frame, addr_of_mut!(iter)) == 0 {
                return None;
            }
            self.next_frame += 1;

            let fragment = std::slice::from_raw_parts(iter.fragment.bytes, iter.fragment.size);
            let frame = decode_image(fragment).map(|image| {
                Frame::from_image(image)
                    .with_offset(iter.x_offset as _, iter.y_offset as _)
                    .with_delay(Duration::from_millis(iter.duration as _))
                    .with_disposal(match iter.dispose_method {
                        libwebp::WEBP_MUX_DISPOSE_BACKGROUND => DisposalMethod::Background,
                        _ => DisposalMethod::None,
                    })
            });

            libwebp::WebPDemuxReleaseIterator(addr_of_mut!(iter));
            Some(frame)
        }
    }
}

impl<P: Pixel> Drop for WebPSequenceDecoder<P> {
    fn drop(&mut self) {
        // SAFETY: the demuxer is owned by this decoder and is not freed anywhere else
        unsafe { libwebp::WebPDemuxDelete(self.demuxer) }
    }
}
