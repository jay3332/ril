//! The Rust Imaging Library. A performant and high-level image processing crate for Rust.
//!
//! See benchmarks and more by viewing the [README](https://github.com/jay3332/ril#ril). It should
//! also be noted that the README is updated more frequently than the documentation.
//!
//! Similarly, you can see the changelog [here](https://github.com/jay3332/ril/blob/main/CHANGELOG.md).
//!
//! # Installation
//! The MSRV (Minimum Supported Rust Version) of this crate is **v1.83.0**.
//!
//! Add the following to your `Cargo.toml` dependencies:
//! ```toml
//! ril = { version = "0", features = ["all"] }
//! ```
//!
//! ## Installing from GitHub
//! You can also use the unstable but latest version by installing from GitHub:
//! ```toml
//! ril = { git = "https://github.com/jay3332/ril", branch = "main", features = ["all"] }
//! ```
//!
//! ## Using `cargo add`
//! You can also run `cargo add ril --features=all`.
//!
//! ## Cargo Features
//! RIL currently depends on a few dependencies for certain features - especially for various image encodings.
//! By default RIL comes with no encoding dependencies, but with the `text`, `resize`, `quantize`, and `gradient` features,
//! which are described below.
//!
//! You can use the `all` feature to enable all features, including encoding features. This enables the widest range of
//! image format support, but adds a lot of dependencies you may not need.
//!
//! For every image encoding that requires a dependency, a corresponding feature can be enabled for it:
//!
//! | Encoding      | Feature | Dependencies                   | Default? |
//! |---------------|---------|--------------------------------|----------|
//! | PNG and APNG  | `png`   | `png`                          | no       |
//! | JPEG          | `jpeg`  | `jpeg-decoder`, `jpeg-encoder` | no       |
//! | GIF           | `gif`   | `gif`                          | no       |
//! | WebP          | `webp`  | `libwebp-sys2`                 | no       |
//!
//! Other features:
//!
//! | Description                                               | Feature    | Dependencies        | Default? |
//! |-----------------------------------------------------------|------------|---------------------|----------|
//! | Font/Text Rendering                                       | `text`     | `fontdue`           | yes      |
//! | Image Resizing                                            | `resize`   | `fast_image_resize` | yes      |
//! | Color Quantization (using NeuQuant)                       | `quantize` | `color_quant`       | yes      |
//! | Gradients                                                 | `gradient` | `colorgrad`         | yes      |
//! | Enable all features,<br/> including all encoding features | `all`      |                     | no       |
//!
//! ### WebP Support limitations
//! WebP support uses `libwebp`, which is a native library. This means that if you try to use the
//! `webp` feature when compiling to a WebAssembly target, it might fail. We plan on making a
//! pure-Rust port of `libwebp` in the future.
//!
//! For ease of use, the `all-pure` feature is provided, which is the equivalent of `all` minus the
//! `webp` feature.
//!
//! # Getting Started
//! Import the prelude which brings commonly used types and crucial traits into scope:
//!
//! ```no_run
//! use ril::prelude::*;
//! ```
//!
//! Because all errors from this crate are of the same type, ril provides a `Result` type
//! which you can use in any function that leverages ril, such as the `main` function:
//!
//! ```no_run
//! use ril::prelude::*;
//!
//! fn main() -> ril::Result<()> {
//!     // code goes here...
//!
//!     Ok(())
//! }
//! ```
//!
//! Now you can use the `?` operator on anything that returns a ``Result`` for convenience.
//!
//! # Brief Guide
//! A quick guide and overview of ril's interface.
//!
//! ## Opening an image
//! The [`open`][Image::open] method should suit your needs:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let image = Image::<Rgb>::open("my_image.png")?;
//! # Ok(()) }
//! ```
//!
//! The sole argument can be anything that implements [`AsRef<Path>`][AsRef], such as
//! a string or a [`Path`][std::path::Path].
//!
//! You might have also noticed that [`Image`] is generic with one type parameter,
//! which can be anything that implements [`Pixel`]. It represents what type of pixel
//! this image has - in this case, the image has RGB pixels.
//!
//! Common pixel formats are [`Rgb`] (colored) and [`Rgba`] (colored with transparency),
//! which are found in the prelude. There are also grayscale counterparts, such as [`Luma`].
//!
//! The file can store its pixels in any format, they are converted to the pixel type of the image. If
//! the image is already open, use [`convert`][Image::convert] to turn it into another pixel type.
//!
//! ### Reading from a byte stream
//! You can also read from raw bytes using [`from_bytes`][Image::from_bytes]:
//!
//! ```ignore
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let bytes = include_bytes!("image.png") as &[u8]; // Replace this with your own image data
//! let image = Image::<Rgb>::from_bytes(ImageFormat::Png, bytes)?;
//! # Ok(()) }
//! ```
//!
//! The first argument is the encoding of the image, and the second is a slice of bytes, or anything
//! that implements [`AsRef<[u8]>`].
//!
//! You can also use [`from_bytes_inferred`][Image::from_bytes_inferred] to
//! infer the format from the byte slice without having to explicitly provide an encoding:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! # let bytes = [0].as_slice();
//! let image = Image::<Rgb>::from_bytes_inferred(bytes)?;
//! # Ok(()) }
//! ```
//!
//! ## Creating your own image
//! You can create your own image using the [`Image::new`][Image::new] method:
//!
//! ```no_run
//! # use ril::prelude::*;
//! let image = Image::new(256, 256, Rgb::new(255, 0, 0));
//! ```
//!
//! The above creates a 256x256 RGB image with all pixels set to red.
//!
//! The first argument is the width of the image, the second is the height, and the third is the
//! fill color. The pixel type of the image can be inferred from this argument, which is why we
//! don't have to specify it explicitly as a type argument - Rust type inference is powerful and
//! infers this for us.
//!
//! ### The `from_fn` method
//! The [`from_fn`][Image::from_fn] method is a shortcut for creating an image from a function:
//!
//! ```no_run
//! # use ril::prelude::*;
//! let image = Image::from_fn(256, 256, |x, y| {
//!     // Do something, maybe with `x` and `y`, and return a pixel
//!     Rgb::new(x as u8, y as u8, 0)
//! });
//! ```
//!
//! The above is just an example. You specify the width, height, and the function that
//! generates the pixels. It should take two parameters - `x` and `y`, which specify the position
//! of the pixel to generate - and return a pixel.
//!
//! ## Encoding and saving images
//! You can encode and save an image to a file with the [`save`][Image::save] method:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! // Here's the red image from before:
//! let image = Image::new(256, 256, Rgb::new(255, 0, 0));
//!
//! image.save(ImageFormat::Png, "output.png")?;
//! # Ok(()) }
//! ```
//!
//! The first argument is the encoding of the image, and the second is the path to the file.
//!
//! You may have noticed this is a bit repetitive, and that it is possible to infer the encoding
//! from the file extension. In cases like this, you can use the slightly slower
//! [`save_inferred`][Image::save_inferred] method:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! # let image = Image::new(256, 256, Rgb::new(255, 0, 0));
//! image.save_inferred("output.png")?;
//! # Ok(()) }
//! ```
//!
//! Now, you do not have to explicitly specify the encoding as it is inferred from the output path.
//!
//! ### Encoding and saving images to memory
//! You can encode images to a memory buffer by using the [`encode`][Image::encode] method:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! # let image = Image::new(256, 256, Rgb::new(255, 0, 0));
//! let mut out = Vec::new();
//! image.encode(ImageFormat::Png, &mut out)?;
//! # Ok(()) }
//!
//! // Do something with `out`
//! ```
//!
//! The first argument is the encoding of the image, and the second is the output buffer that must
//! implement [`Write`][std::io::Write].
//!
//! There is no filename to infer the encoding from, so in this case you have to explicitly
//! specify the encoding.
//!
//! ## Manipulating images
//! Now that you know how to create and save images, let's look at some of the ways we can modify
//! them!
//!
//! ### Inverting images
//! A common manipulation method would be inverting every pixel in the image. To do this, there are
//! two methods which you can use:
//!
//! - [`invert`][Image::invert]: Inverts the image in-place
//! - [`inverted`][Image::inverted]: Consumes the image and returns a new image with the inverted pixels
//!
//! A common pattern you'll see in this crate is that many methods have an in-place method and a
//! not-in-place counterpart, in which the former can be useful for method chaining. One usually does
//! not have any memory or performance benefits over the other.
//!
//! Anyhow, here's how you'd invert an image:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let mut image = Image::new(256, 256, Rgb::new(255, 0, 0));
//! image.invert();
//! image.save_inferred("output.png")?;
//! # Ok(()) }
//! ```
//!
//! `(255, 0, 0)` (red) inverts to `(0, 255, 255)` (cyan), so that should be the color of the
//! output image.
//!
//! We can also use the [`std::ops::Not`] trait to invert an image:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let image = Image::new(256, 256, Rgb::new(255, 0, 0));
//! (!image).save_inferred("output.png")?;
//! # Ok(()) }
//! ```
//!
//! Seems to be a bit cleaner than the first way, but it really just comes down to preference...
//! and whether or not you have ownership of the image object; you likely want to stay away from
//! cloning images for no benefit as it is a very expensive operation.
//!
//! If the image has an alpha channel, it is left as it is. Otherwise, inverting an opaque image would
//! make it entirely transparent.
//!
//! ### Changing colors
//! There are more methods which change the color of every pixel, all of which have a counterpart that
//! returns the image instead:
//!
//! - [`brighten`][Image::brighten] and [`darken`][Image::darken]
//! - [`hue_rotate`][Image::hue_rotate]
//! - [`map_colors`][Image::map_colors], which takes any function that maps a color to another one
//!
//! For everything else, you can access individual pixels:
//!
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(256, 256, Rgb::black());
//!
//! image.set_pixel(1, 2, Rgb::new(255, 0, 0));
//! assert_eq!(image.pixel(1, 2), &Rgb::new(255, 0, 0));
//!
//! // Or modify all of them, given their coordinates
//! image.map_in_place(|x, y, pixel| pixel.b = (x + y) as u8);
//! assert_eq!(image.pixel(1, 2), &Rgb::new(255, 0, 3));
//! ```
//!
//! ### Changing the size and orientation
//! ```
//! # use ril::prelude::*;
//! let image = Image::new(300, 200, Rgb::white())
//!     // The left, top, right, and bottom bounds of the area to keep
//!     .cropped(50, 0, 250, 100)
//!     .rotated(90)
//!     // Flips the image horizontally. To flip it vertically, use `flipped`
//!     .mirrored();
//!
//! assert_eq!(image.dimensions(), (100, 200));
//! ```
//!
//! Images can be scaled to a new size with [`resize`][Image::resize], which takes the algorithm to use:
//!
#![cfg_attr(feature = "resize", doc = "```")]
#![cfg_attr(not(feature = "resize"), doc = "```ignore")]
//! # use ril::prelude::*;
//! let mut image = Image::new(300, 200, Rgb::white());
//! image.resize(150, 100, ResizeAlgorithm::Lanczos3);
//!
//! assert_eq!(image.dimensions(), (150, 100));
//! ```
//!
//! ## Drawing on images
//! Anything that implements [`Draw`] can be drawn on an image using [`draw`][Image::draw]. This includes
//! shapes such as [`Rectangle`], [`Ellipse`], [`Polygon`], and [`Line`]:
//!
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(256, 256, Rgb::white());
//!
//! image.draw(
//!     &Rectangle::at(16, 16)
//!         .with_size(64, 32)
//!         .with_fill(Rgb::new(255, 0, 0)),
//! );
//! image.draw(
//!     // The center of the circle, followed by its radius
//!     &Ellipse::circle(128, 128, 50)
//!         .with_fill(Rgb::new(0, 0, 255))
//!         .with_border(Border::new(Rgb::black(), 4)),
//! );
//!
//! assert_eq!(image.pixel(20, 20), &Rgb::new(255, 0, 0));
//! assert_eq!(image.pixel(128, 128), &Rgb::new(0, 0, 255));
//! ```
//!
//! Everything outside of the image is cut off.
//!
//! ### Transparency
//! By default, the drawn pixels replace the ones of the image, even if they are translucent. To blend
//! them with the image, use [`OverlayMode::Merge`]. This can be set for each object, or for everything
//! that is drawn on an image:
//!
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(64, 64, Rgba::white()).with_overlay_mode(OverlayMode::Merge);
//! let black = Rgba::new(0, 0, 0, 51); // An opacity of 20%
//!
//! image.draw(&Rectangle::at(0, 0).with_size(32, 32).with_fill(black));
//! assert_eq!(image.pixel(0, 0), &Rgba::new(204, 204, 204, 255));
//! ```
//!
//! ### Pasting images
//! Images can be drawn on other images with [`paste`][Image::paste]:
//!
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(256, 256, Rgb::white());
//! let other = Image::new(32, 32, Rgb::black());
//!
//! image.paste(100, 50, &other);
//! assert_eq!(image.pixel(100, 50), &Rgb::black());
//! ```
//!
//! To only paste some of the pixels, use [`paste_with_mask`][Image::paste_with_mask].
//!
//! ### Gradients
//! Shapes do not have to be filled with a single color. They can also be filled with an image, or with a
//! [`LinearGradient`], [`RadialGradient`], or [`ConicGradient`]:
//!
#![cfg_attr(feature = "gradient", doc = "```")]
#![cfg_attr(not(feature = "gradient"), doc = "```ignore")]
//! # use ril::prelude::*;
//! use ril::colors::{BLUE, RED};
//!
//! let gradient = LinearGradient::new()
//!     .with_colors([RED, BLUE])
//!     .with_angle_degrees(45.0);
//!
//! let mut image = Image::new(256, 256, Rgb::white());
//! image.draw(&Ellipse::circle(128, 128, 100).with_fill(gradient));
//! ```
//!
//! Use [`Image::from_fill`] to fill an entire image. If you draw large gradients and can accept colors
//! that are slightly off, [`with_exact(false)`][LinearGradient::with_exact] makes this multiple times
//! faster.
//!
//! ### Rendering text
//! A [`TextSegment`] draws text using a single [`Font`]:
//!
#![cfg_attr(feature = "text", doc = "```no_run")]
#![cfg_attr(not(feature = "text"), doc = "```ignore")]
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let mut image = Image::new(512, 256, Rgb::black());
//! // The second argument is the size to optimize the font for, any other size can be used too
//! let font = Font::open("Arial.ttf", 36.0)?;
//!
//! image.draw(&TextSegment::new(&font, "Hello, world!", Rgb::white()).with_position(20, 20));
//! # Ok(()) }
//! ```
//!
//! A [`TextLayout`] is slower, but can combine multiple segments with different fonts, sizes, and colors.
//! It can also be aligned, and its dimensions can be retrieved before drawing it:
//!
#![cfg_attr(feature = "text", doc = "```no_run")]
#![cfg_attr(not(feature = "text"), doc = "```ignore")]
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! # let mut image = Image::new(512, 256, Rgb::black());
//! let font = Font::open("Arial.ttf", 36.0)?;
//! let bold = Font::open("Arial Bold.ttf", 36.0)?;
//!
//! let (x, y) = image.center();
//! let layout = TextLayout::new()
//!     .centered() // The position is the center of the text, rather than its top left corner
//!     .with_position(x, y)
//!     .with_wrap(image.width(), WrapStyle::Word)
//!     .with_segment(&TextSegment::new(&font, "Here is some ", Rgb::white()))
//!     .with_segment(&TextSegment::new(&bold, "bold text", Rgb::white()));
//!
//! image.draw(&layout);
//! # Ok(()) }
//! ```
//!
//! ## Using a part of an image
//! An [`ImageView`] references a rectangular part of an image without copying it, similar to how a slice
//! references a part of a [`Vec`]. Methods that only have to read an image accept views as well:
//!
//! ```
//! # use ril::prelude::*;
//! let image = Image::from_fn(256, 256, |x, y| Rgb::new(x as u8, y as u8, 0));
//!
//! // The left, top, right, and bottom bounds of the view
//! let view = image.view(100, 100, 200, 200);
//! assert_eq!(view.pixel(0, 0), &Rgb::new(100, 100, 0));
//!
//! let mut other = Image::new(100, 100, Rgb::black());
//! other.paste(0, 0, view);
//! ```
//!
//! An [`ImageViewMut`] can also be modified. Everything outside of it stays the same, which makes it
//! possible to only draw on, filter, or invert a part of an image. See the [`view`] module for more.
//!
//! ## Filters
//! Filters such as blurs change each pixel based on the ones around it. They are applied in place with
//! [`apply_filter`][Image::apply_filter], or to a new image with [`filtered`][Image::filtered]:
//!
//! ```
//! # use ril::prelude::*;
//! let mut image = Image::new(256, 256, Rgb::white());
//! image.apply_filter(&GaussianBlur::new(2.0));
//! // Only sharpen the top left corner
//! image.view_mut(0, 0, 64, 64).apply_filter(&Convolution::sharpen(1.0));
//! ```
//!
//! See the [`filter`] module for a list of all filters, and for how to create your own convolutions.
//!
//! ## Paletted images
//! The pixels of an image can also be indices into a palette, for which the [`Paletted8`] pixel type is
//! used. Such images are smaller, and changing their colors only has to change the palette:
//!
//! ```
//! # use ril::prelude::*;
//! let image = Image::from_fn(256, 256, |x, _| if x < 128 { Rgb::black() } else { Rgb::white() });
//! // The argument is the maximum amount of colors in the palette
//! let mut image: Image<Paletted8<Rgb>> = image.quantize(255);
//! assert_eq!(image.palette().unwrap().len(), 2);
//!
//! image.invert();
//! assert_eq!(image.color_at(0, 0), Rgb::white());
//! ```
//!
//! See the [`palette`] module for how to use colors that are not in the palette yet.
//!
//! ## Animated images
//! An [`ImageSequence`] is made up of [`Frame`]s, which are images with additional data such as a delay.
//! Frames dereference to an [`Image`], so all of its methods can be used on them.
//!
//! [`ImageSequence::open`] decodes one frame at a time, so they never have to be in memory all at once:
//!
//! ```no_run
//! # use ril::prelude::*;
//! # fn main() -> ril::Result<()> {
//! let mut output = ImageSequence::<Rgba>::new();
//!
//! for frame in ImageSequence::<Rgba>::open("sample.gif")? {
//!     let mut frame = frame?;
//!     frame.invert();
//!     output.push_frame(frame);
//! }
//!
//! output.save_inferred("inverted.gif")?;
//! # Ok(()) }
//! ```
//!
//! This does collect all of the new frames before saving them. They can also be encoded one at a time by
//! using an [`Encoder`] directly:
//!
#![cfg_attr(feature = "gif", doc = "```no_run")]
#![cfg_attr(not(feature = "gif"), doc = "```ignore")]
//! # use ril::prelude::*;
//! use ril::encodings::gif::GifEncoder;
//! use std::fs::File;
//!
//! # fn main() -> ril::Result<()> {
//! let mut frames = ImageSequence::<Rgba>::open("sample.gif")?;
//!
//! // The encoder needs to know the size of the image, which it gets from the first frame
//! let first = frames.next().expect("there are no frames")?;
//! let mut encoder = GifEncoder::new(File::create("inverted.gif")?, &first)?;
//!
//! encoder.add_frame(&first.map_image(|image| image.inverted()))?;
//! for frame in frames {
//!     encoder.add_frame(&frame?.map_image(|image| image.inverted()))?;
//! }
//! encoder.finish()?;
//! # Ok(()) }
//! ```

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::module_name_repetitions,
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::doc_markdown,
    clippy::multiple_crate_versions // these come from dependencies, so they are not up to us
)]

#[macro_use]
mod multiversion; // macros can only be used after they are defined

#[cfg(any(feature = "png", feature = "jpeg", feature = "gif", feature = "webp"))]
mod codec;
pub mod colors;
pub mod draw;
pub mod encode;
pub mod encodings;
pub mod error;
pub mod fill;
pub mod filter;
mod format;
#[cfg(feature = "gradient")]
pub mod gradient;
mod image;
pub mod palette;
pub mod pixel;
pub mod quantize;
#[cfg(feature = "resize")]
mod resize;
pub mod sequence;
#[cfg(feature = "text")]
pub mod text;
pub mod view;

macro_rules! inline_doc {
    ($($token:item)*) => {
        $(#[doc(inline)] $token)*
    }
}

inline_doc! {
    pub use crate::image::{Banded, Image, OverlayMode};
    pub use draw::{Border, BorderPosition, Draw, Ellipse, Line, Paste, Polygon, Rectangle};
    pub use encode::{Decoder, Encoder, EncoderMetadata, SingleFrameIterator, FrameIterator};
    pub use encodings::ColorType;
    pub use error::{Error, Result};
    #[cfg(feature = "gradient")]
    pub use gradient::{
        BlendMode as GradientBlendMode,
        Interpolation as GradientInterpolation,
        GradientPosition,
        LinearGradient,
        RadialGradient,
        ConicGradient,
        RadialGradientCover,
    };
    pub use fill::{Fill, IntoFill};
    pub use filter::{
        BoxBlur, Convolution, DynamicKernel, Filter, GaussianBlur, Median, Sobel, StaticKernel, UnsharpMask,
    };
    pub use format::ImageFormat;
    pub use palette::{PaletteMap, PaletteResolver, Resolved};
    pub use pixel::{
        Alpha, BitPixel, Channels, Dynamic, DynamicSubpixel, Luma, Paletted, Paletted8, Pixel, Rgb, Rgba,
        TrueColor,
    };
    pub use quantize::Quantizer;
    #[cfg(feature = "resize")]
    pub use resize::FilterType as ResizeAlgorithm;
    pub use sequence::{DisposalMethod, Frame, ImageSequence, LoopCount};
    #[cfg(feature = "text")]
    pub use text::{
        Font, HorizontalAnchor, TextAlign, TextLayout, TextSegment, VerticalAnchor, WrapStyle,
    };
    pub use view::{ImageView, ImageViewMut};
}

/// The crate prelude exports. Importing this with a wildcard will import most items from RIL that
/// can be useful for image processing, along with bringing crucial traits into scope.
///
/// # Example
/// ```no_run
/// use ril::prelude::*;
///
/// // Prelude imported Image and Rgb
/// let image = Image::new(100, 100, Rgb::new(255, 0, 0));
/// // Prelude imported the Banded trait
/// let (r, g, b) = image.bands();
/// ```
pub mod prelude {
    pub use super::{
        Alpha, Banded, BitPixel, Border, BorderPosition, BoxBlur, ColorType, Convolution, Decoder,
        DisposalMethod, Draw, Dynamic, DynamicKernel, DynamicSubpixel, Ellipse, Encoder,
        EncoderMetadata, Fill, Filter, Frame, FrameIterator, GaussianBlur, Image, ImageFormat,
        ImageSequence, ImageView, ImageViewMut, IntoFill, Line, LoopCount, Luma, Median,
        OverlayMode, PaletteMap, PaletteResolver, Paletted, Paletted8, Paste, Pixel, Polygon,
        Rectangle, Resolved, Rgb, Rgba, SingleFrameIterator, Sobel, StaticKernel, TrueColor,
        UnsharpMask,
    };

    #[cfg(feature = "resize")]
    pub use super::ResizeAlgorithm;
    #[cfg(feature = "gradient")]
    pub use super::{
        ConicGradient, GradientBlendMode, GradientInterpolation, GradientPosition, LinearGradient,
        RadialGradient, RadialGradientCover,
    };
    #[cfg(feature = "text")]
    pub use super::{
        Font, HorizontalAnchor, TextAlign, TextLayout, TextSegment, VerticalAnchor, WrapStyle,
    };
}
