# Changelog

All notable changes to this project will be documented in this file. This changelog was created during the development
of v0.5, therefore all changes logged prior to v0.5 may not be accurate and are only based on previous Git commits.

Versions prior to v0.7 are not tagged/released on GitHub.

## v0.11 (dev)

### Breaking Changes

- Paletted pixels no longer store an internal palette reference `&[P]`. The palette belongs to the
  `Image`, not to each pixel.
  - `PalettedRgb` and `PalettedRgba` are replaced by a single generic `Paletted8<C: TrueColor>`.
    Use `Paletted8<Rgb>` and `Paletted8<Rgba>`; `Paletted8<C>` also works for other true colors.
  - `Paletted8<C>` is one byte wide with no lifetime parameter, so it is `Copy`, `Default`, and
    constructible from raw bytes. The `Paletted<'p>` lifetime is gone from the entire crate, along
    with the `unsafe` it forced in `Image::from_paletted_pixels`.
  - The getter method `Paletted::color` now takes an argument `palette: &[P]`, where you must
    specify the palette of the image. Prefer `Image::color_at(x, y)`, which has access to both
    halves and needs no palette argument.

- `Pixel` no longer requires `Not<Output = Self>`. Inverting a bare palette index is meaningless, so
  inversion is expressed over `Pixel::Color` instead — which is the pixel's own type for true-color
  pixels and the palette's color type for paletted ones. `Image::invert`, `Image::inverted`, and
  `!image` now carry a `P::Color: Not<Output = P::Color>` bound, which is satisfied automatically
  for every true-color pixel type.

- `Image::brighten`, `Image::darken`, `Image::brightened`, and `Image::darkened` now take
  `<P::Color as Pixel>::Subpixel` rather than `P::Subpixel`, and `Image::hue_rotate[d]` is bound on
  `P::Color: TrueColor` rather than `P: TrueColor`. These are unchanged for true-color images, where
  `P::Color` is `P`, and are what let the operations apply to a palette.

- `Image::palette` is now backed by an `Arc<[P::Color]>` instead of a `Box<[P::Color]>`. Cloning an
  image, or a frame of an animation, now shares the palette rather than copying it. `palette_mut`
  copies on write, so a mutation through one clone never disturbs the others.
  `EncoderMetadata::palette` is likewise an `Arc<[P::Color]>`.

- `Image::data` is no longer a public field, as changing its length could cause encoders to read out
  of bounds. Use `Image::data`, `Image::data_mut`, and `Image::into_data` instead.
  - `Image::map_data` now panics if the length of the data changes.
  - `Image::crop` and `Image::cropped` now panic if the bounding box is outside of the image.
  - Constructing an image from no pixels, or one with more than `u32::MAX` pixels, now panics.

- Using an image format that is not supported or enabled now returns `Error::UnsupportedFormat`
  instead of panicking.

- `ImageSequence::from_read_inferred` no longer requires the reader to implement `Write`.

- `FrameIterator::loop_count` now returns the actual loop count for GIFs, rather than always
  `LoopCount::Infinite`. GIFs which do not specify one are only played once.

- Images are now passed around as views in most places, see `ImageView` and `ImageViewMut` below. Passing a reference to
  an image still works wherever a view is accepted.
  - `Draw::draw` now takes a `&mut ImageViewMut<'_, P>` rather than an `impl DerefMut<Target = Image<P>>`. The trait can
    now be used as a trait object (`dyn Draw<P>`) as well.
  - `Fill::plot` and `Fill::plot_with_alpha` now take a `&mut ImageViewMut<'_, P>`.
  - The images and masks of `Paste` and `ImageFill` are now stored as an `ImageView`.
  - `Encoder::encode_static` and `ImageFormat::run_encoder` now take an `impl Into<ImageView<P>>`.

- Rework the `Filter` trait
  - `Filter` is now generic over the pixel type of the input (`Filter<P>`) instead of having an associated `Input` type,
    so a single filter can support multiple types of pixels.
  - Both `Filter::apply_pixel` and `Filter::apply_image` now take an `ImageView`, and `Filter::apply_pixel` no longer
    takes the pixel itself.
  - `filter::Mask` now takes an `impl Into<ImageView<BitPixel>>` as its mask.
  - Remove `filter::Brightness`. Use `Image::brighten` and `Image::darken` instead.

- Inverting `Rgba` pixels, and images made up of them, no longer inverts the alpha value. Inverting an
  opaque image used to result in one that is fully transparent.

- The minimum supported Rust version is now v1.83.0.

- All image encodings are now implemented in pure Rust as a part of this crate, so `png`, `jpeg-decoder`, `jpeg-encoder`,
  `gif`, `libwebp-sys2`, and `color_quant` are no longer dependencies
  - There is no longer anything to link to, and WebP now works on WebAssembly targets. The `all-pure` and
    `static` features still exist, but the former is the same as `all` and the latter does nothing
  - Encoding lossless WebP images now also keeps the colors of pixels that are entirely transparent
  - Decoding a WebP animation as an image now returns its first frame instead of an error
  - Images are quantized by a new algorithm instead of NeuQuant, so the resulting colors are different

- Rename the `L` pixel type to `Luma`
  - `ril::pixel::L` is now `ril::pixel::Luma`
  - `ril::pixel::Dynamic::L` is now `ril::pixel::Dynamic::Luma`
  - `ril::encodings::PixelType::L` is now `ril::encodings::PixelType::Luma`
  - `ril::encodings::PixelType::LA` is now `ril::encodings::PixelType::LumaA`

- Rename `from_reader[_inferred]` methods to `from_read[_inferred]`
  - `ril::Image::from_reader` is now `ril::Image::from_read`
  - `ril::Image::from_reader_inferred` is now `ril::Image::from_read_inferred`
  - `ril::ImageSequence::from_reader` is now `ril::ImageSequence::from_read`
  - `ril::ImageSequence::from_reader_inferred` is now `ril::ImageSequence::from_read_inferred`
  - `ril::Font::from_reader` is now `ril::Font::from_read`

- Combine `TextSegment::with_wrap` and `TextSegment::with_width` into just `TextSegment::with_wrap(max_width, wrap_style)`, \
  and combine `TextLayout::with_wrap` and `TextLayout::with_width` into just `TextLayout::with_wrap(max_width, wrap_style)`
  - The two properties were only useful when both were specified, so they were combined into one function

- `TextSegment` now has two lifetime generics: `TextSegment<'font, 'text, P>`.
  - This is such that the text itself can be represented as a `&'text str`, removing the need to reallocate and clone
    the rendered string. 
    - *This also has the added benefit of making `TextSegment::new` a `const fn` (though font loading cannot be `const`, so this isn't a huge deal)*
  - `TextSegment::new`, `TextLayout::push_basic_text`, and `TextLayout::with_basic_text`
    now takes a `&str` as the text parameter rather than an `impl AsRef<str>`. \
    For example, if you used to pass in a `String` into one of these methods, you must now explicitly 
    convert into a `&str` (e.g. use the `Deref` trait: `&text == &*text`)

### New Features

- Pure per-pixel color operations are now palette-native: `invert`, `brighten`, `darken`, and
  `hue_rotate` rewrite a paletted image's palette and leave its index buffer untouched. This is
  `O(palette)` rather than `O(width * height)` — for a 4K image with a 256-color palette that is
  roughly five orders of magnitude fewer operations — and it is exactly correct rather than
  panicking, which is what these did before.
  - `Image::map_colors` exposes this directly, backed by the new `Pixel::map_colors_in_place` hook.

- New `ril::palette` module for operations that can introduce colors the palette does not have —
  drawing, compositing, blurring, resizing — which now take an explicit policy instead of panicking.
  - `PaletteResolver::{Strict, Nearest, Grow}` chooses between failing, snapping to the closest
    existing color, and appending to the palette. `Nearest` is the default.
  - `PaletteMap` is a reverse color-to-index lookup built once per operation rather than rescanning
    the palette per pixel: a hash hit for colors already in the palette, and an amortized `O(1)`
    RGB555 cube lookup for those that are not, in place of a 128-comparison average scan.
  - `Resolved<'p, C>` is a short-lived pairing of an index with its palette, produced on demand by
    iterators. It gives the ergonomics of a pixel that carried its own palette reference without
    the per-pixel storage cost.

- New methods on `Image<Paletted8<C>>`:
  - `color_at`, `get_color`, `resolved`, `resolved_pixels`, `resolved_colors`, and `to_true_color`
    for resolving indices to colors.
  - `set_color`, `edit_colors`, and `draw_colors` for editing in color space under a
    `PaletteResolver`. `edit_colors` leaves the image untouched if resolution fails.
  - `used_colors`, `shrink_palette`, and `truncate_palette` for emitting a smaller color table than
    a full 256 entries. `Image::quantize` now truncates automatically, and the GIF encoder writes
    only as many color table entries as a frame actually references.
  - `palette_arc`, `set_palette`, and `shares_palette_with` for sharing one palette across images —
    a global color table across every frame of an animation stores one palette rather than one per
    frame, and `shares_palette_with` is an `O(1)` pointer comparison.

- Add `ImageView` and `ImageViewMut`, which are to `Image` what slices are to arrays. They reference a rectangular part of
  an image without copying any pixels
  - Create them with `Image::view` and `Image::view_mut`, or `Image::get_view` and `Image::get_view_mut` if the bounding
    box could be outside of the image
  - Views can be drawn on, pasted, used as masks and fills, filtered, resized, and encoded, just like images
  - Use `ImageViewMut::split_at_row` to modify two parts of an image at the same time, for example using multiple threads

- Add common filters and convolutions to `ril::filter`, and `Image::filtered` and `Image::apply_filter` to apply them
  - Blur images with `GaussianBlur` and `BoxBlur`
  - Sharpen images with `UnsharpMask` and `Convolution::sharpen`
  - Find edges with `Sobel` and `Convolution::edges`
  - Remove noise with `Median`
  - Emboss images with `Convolution::emboss`
  - Use `Convolution` with any other kernel:
    - `StaticKernel` has a size that is known at compile time. All of its methods are `const`, so kernels can be
      created, combined, and normalized entirely at compile time
    - `DynamicKernel` has a size that is only known at runtime
    - Implement the `Kernel` trait for anything else

- Add `Frame::offset`, `Frame::set_offset`, and `Frame::with_offset`, which are the position of a frame on the canvas
  of the animation ([#40](https://github.com/jay3332/ril/issues/40))
  - This is supported by the GIF, PNG, and WebP encoders and decoders
- Add preset color constants (`ril::colors`)
  - Includes all colors in the list of X11/CSS3 color names
- Add `PngEncoderOptions::new`
- Add ability to modify text line height ([#35](https://github.com/jay3332/ril/pull/35))
  - This adds `TextLayout::with_line_height`  and `TextSegment::with_line_height`
- Add `TextLayout::with_capacity`
- Add `TextLayout::at(x, y)` as a shortcut to `TextLayout::new().with_position(x, y)`
- Add `{Linear, Radial, Conic}Gradient::with_colors` and `{Linear, Radial, Conic}Gradient::with_colors_and_positions`
- Implement `FromIterator<P>` and `FromIterator<(P, f64)>` for `LinearGradient`, `RadialGradient`, and `ConicGradient`
  - This allows you to create a gradient from an iterator of colors or an iterator of `(color, position)` pairs
- Add `Pixel::slice_as_bytes`, which returns the bytes of multiple pixels without copying them if possible
- Add `Image::from_fill`
- Add `{Linear, Radial, Conic}Gradient::with_exact`, which can be disabled to draw large gradients multiple times faster
  with colors that are slightly off
- Add `Fill::plot_row`, `Pixel::overlay_row`, and `Pixel::overlay_row_with`, which overlay multiple pixels at once
- Add `LoopCount::count_or`
- The `all` and `all-pure` features now enable the `gradient` feature
- Add `Rgb[a]::from_u32`

- `Image::inverted` is no longer deprecated, since it is easier to read than `!image` when chaining methods

### Fixes

- WebP images are no longer decoded by a version of libwebp that is vulnerable to CVE-2023-4863
- Fix decoding animated WebP images, which used memory that was already freed
- Fix memory leaks and a double free in the WebP encoder
- Fix undefined behavior when inverting `Rgb` pixels and when drawing lines
- Fix PNGs with 1, 2, or 4 bits per sample, and 16-bit PNGs and JPEGs, decoding to the wrong colors
- Fix PNGs with fewer transparency entries than palette entries losing the rest of their palette
- Fix encoding images with `BitPixel` pixels as PNGs
- Fix APNG frames keeping the size of the frame before them, and delays with a denominator of zero
- Fix JPEGs and GIFs that are larger than 65535x65535 being encoded with truncated dimensions
- Fix blending `Luma` pixels
- Fix blending `Rgba` pixels rounding down, which made results up to one level too dark
- Fix images with few unique colors being quantized lossily if their colors change often between neighboring pixels
- Fix resizing paletted images, which interpolated between indices instead of colors
- Fix quantizing images to more colors than what can be indexed
- Fix gradients on lines that are perfectly horizontal or vertical
- Fix gradients being drawn too dark. Colors were written as linear RGB rather than sRGB, so a gradient from
  `Rgb::new(128, 128, 128)` to itself was drawn as `Rgb::new(55, 55, 55)`
  - Colors between those of a gradient are now blended in linear RGB by default, as documented. If you relied on how
    this used to look, use `BlendMode::Rgb` instead
- Fix filled circles, thick lines, and gradients on ellipses if they are cut off by the top or left edge of the image
- Fix translucent ellipses and rounded lines blending some of their rows multiple times
- Fix rectangles missing parts of their border if it reaches past the top or left edge of the image
- Fix undefined behavior when drawing gradients that only have a single color
- Fix rounding errors when converting some colors to `Luma`
- Fix panics when inferring the format of short files, and when parsing hex codes with non-ASCII characters
- The PNG encoder wrote palette entries in the palette color type's own representation, which
  produced a corrupt `PLTE` chunk for any palette whose color was not 3 bytes wide. Entries are now
  normalized to RGB triples.

### Performance

- Improve performance when reading from and writing to files
- Decoding PNG, JPEG, GIF, and WebP images is up to 3x faster
- Quantizing images with few unique colors is up to 50x faster
- Encoding and resizing images no longer copies all of their pixels first if they are already stored as bytes
- Pasting images is up to 5x faster, and blending `Rgba` pixels is up to 2x faster
- Rotating, flipping, and cropping images is 1.5-5x faster
- Inverting `Rgb` images is up to 7x faster, and brightening or darkening them is up to 50x faster
- `Image::from_fn` is up to 5x faster, and converting between pixel types is up to 2x faster
- Drawing rectangles, ellipses, and polygons is 3-60x faster
- Drawing text is about 2x faster if it contains the same characters multiple times
- Drawing gradients is 7-12x faster, or 35-50x faster if they do not have to be exact
- Encoding PNGs and lossless WebPs of text, screenshots, and similar graphics is up to 2x faster, and mostly results in
  smaller files
- Encoding PNGs, GIFs, and lossless WebPs, as well as decoding JPEGs, makes use of AVX2 and BMI2 on x86-64 processors
  that support them, which is detected when running the program
- Encoding GIFs with few unique colors in each frame is up to 2.5x faster

## v0.10.3 (2024-09-23)
- Fix GIF encoding issues as produced in [#38](https://github.com/jay3332/ril/issues/38)

## v0.10.2 (2024-09-22)
- Fix text alignment rendering duplicately ([#28](https://github.com/jay3332/ril/issues/28))
- Fix `TextLayout`s with varying fonts not registering properly ([#29](https://github.com/jay3332/ril/issues/29))
- Fix paletted images panicking when attempting to encode as GIFs

## v0.10.1 (2023-10-14)

- Fix encoding image sequences not respecting delay and disposal method
- Fix tests/doctests 

## v0.10 (2023-10-12)

### Major encoder/decoder interface changes
v0.10 introduces a major overhaul to the `Encoder`/`Decoder` interfaces.

- **Add support for lazy encoding of image sequences!**
  - The `Encoder` trait has been overhauled
    - New associated type `<_ as Encoder>::Config` for configuring specific encoders
    - Encoding logic between static images and image sequences are now unified: main encoding logic will occur in
      `Encoder::add_frame`
    - Shortcut associated methods `Encoder::encode_static` and `Encoder::encode_sequence` have been added
    - Encoders now take *metadata*, which can be an `&Image`, `&Frame`, or `EncoderMetadata`
      - You can derive an `EncoderMetadata` from an `Image` or `Frame` with the `From`/`Into` trait
        (i.e. `EncoderMetadata::from(&image)`)
    - See below to see how you can lazily encode a stream of frames into a GIF
- Remove `DynamicFrameIterator`
  - Replaced with `Box<dyn FrameIterator<_>>`
  - The new `SingleFrameIterator` struct allows for iterating over a single static image
- `ImageFormat` struct is now moved into a private standalone `format` module.
  - This is breaking if you were importing `ril::image::ImageFormat` (use `ril::ImageFormat` instead)

#### Example: Lazily encoding a GIF
```rust
use std::fs::File;
use std::time::Duration;
use ril::encodings::gif::GifEncoder; // import the encoder for your desired format
use ril::prelude::*;

fn main() -> ril::Result<()> {
    let mut dest = File::create("output.gif")?;
    // Create a new 256x256 RGB image with a black background
    let black_image = Image::new(256, 256, Rgb::black());
    // Create a new 256x256 RGB image with a white background
    let white_image = Image::new(256, 256, Rgb::white());
    // Prepare the encoder, using one of our images as metadata
    // note: the image ONLY serves as metadata (e.g. dimensions, bit depth, etc.),
    //       it is not encoded into the GIF itself when calling `Encoder::new`
    // note: you will see what `into_handle` does later 
    let mut encoder = GifEncoder::new(&mut dest, &image)?;
  
    // Lazily encode 10 frames into the GIF
    for i in 0..10 {
        // Create a new frame with a delay of 1 second
        let frame = if i % 2 == 0 { black_image.clone() } else { white_image.clone() };
        let frame = Frame::from_image(frame).with_delay(Duration::from_secs(1));
        // Add the frame to the encoder
        encoder.add_frame(&frame)?;
    }
    
    // Finish the encoding process
    encoder.finish()
}
```

### Other breaking changes
- Image generic type `P` does not have a default anymore
  - In other words: `struct Image<P: Pixel = Dynamic>` is now `struct Image<P: Pixel>`
  - This means when you create a new image, you will need to specify the pixel type:
    - `Image::<Rgb>::new(256, 256, Rgb::black())`
    - `Image::<Dynamic>::open("image.png")?`
  - You can add a type alias `type DynamicImage = Image<Dynamic>;` if you want to keep the old behavior
- `LinearGradientInterpolation` renamed to `GradientInterpolation`
- `LinearGradientBlendMode` renamed to `GradientBlendMode`
- Removes `Pixel::inverted` in favor of `std::ops::Not`
  - Instead of `pixel.inverted()`, you can now do `!pixel`
    - `image.inverted()` is removed and replaced with `!image`
  - This is not the same as the old `Pixel::inverted` as it will also invert alpha
  - Adds various implementations for `Image<Rgba>`:
    - `Image::<Rgba>::split_rgb_and_alpha` splits the image into `(Image<Rgb>, Image<L>)`
    - `Image::<Rgba>::from_rgb_and_alpha` creates an RGBA image from `(Image<Rgb>, Image<L>)`
    - `Image::<Rgba>::map_rgb_pixels` maps only the R@claGB pixels of the image
      - Allows for `image.map_rgb_pixels(|p| !p)` for the previous behavior
    - `Image::<Rgba>::map_alpha_pixels` maps only the alpha pixels of the image
- `Fill`/`IntoFill` structs are now moved into a standalone `fill` module.
- Differentiate text anchor and text alignment
  - `TextLayout::{centered, with_horizontal_anchor, with_vertical_anchor}` will now change the text *anchor* but
    not the *alignment* the text
  - Adds `TextAlign` enum for text alignment (left, center, right)
  - Adds `TextLayout::with_align` to specify text alignment
  - This is a breaking change behavior-wise
    - For example, if you have `.centered()` in your code, you will need to change it to
      `.with_align(TextAlign::Center).centered()` to produce the same results.
- `Error::IOError` renamed to `Error::IoError`

### Other changes
- Implement `std::error::Error` for `Error`
- Add radial gradients via `RadialGradient`
  - This adds `GradientPosition` and `RadialGradientCover` enums
- Add conic gradients via `ConicGradient`
- Add `Rectangle::at` method, which creates a rectangle at specified coordinates.
- Add `Rectangle::square` to create a rectangle with equal side lengths
- Document `Fill`/`IntoFill` structs
- Add `ImageFill` fill struct for image-clipped fills.
  - `IntoFill` is implemented for `&Image`.
- Add `ResizeAlgorithm::Tile` which repeats copies of the image to fill the target dimensions

#### Performance improvements

- `Not` (invert/negation) for `Rgb` is much more efficient in release mode

#### Bug fixes
- Fix `Line` panicking with reversed vertices
  - This error was most commonly encountered with rendering `Polygon` with borders or antialiasing
- Fix compile-time errors when enabling `jpeg` feature without enabling the `gif` feature
- Fix memory leaks when encoding/decoding WebP images

#### Deprecated methods
- `Rectangle::new` deprecated in favor of `Rectangle::at`. Additionally, identical behavior can be found with
  `<Rectangle as Default>::default`.

## v0.9 (2022-12-13)
### Breaking changes
- `Pixel::force_into_rgb[a]` method is now replaced with `Pixel::as_rgb[a]`, which also takes self by reference instead
  of by value.
- All provided `Draw` objects (but not the `Draw` trait itself) are now generic over `F: IntoFill` instead of `P: Pixel`
  - The trait `IntoFill` is explained below
  - There should be no change in usage because for any `P: Pixel`, `P` is implemented for `IntoFill`
  - If you are extracting the fill color from a `Draw` object, you will need to access the `.color()` method on
    the `SolidColor` struct. It is a `const fn`.
  - The `Draw` trait is still generic over `P: Pixel`, no changes there

### Other changes
- `ColorType::is_dynamic` is now a `const fn`
- Add `ColorType::has_alpha` for whether the color type has an alpha channel
- Add new `Fill` trait, used to represent a fill color (or gradient, see below) for a `Draw` object. This replaces the
  simple `Pixel` trait previously used for this purpose.
  - Add new `IntoFill` trait, which provides a way to convert anything to a `Fill` object
    - Associated type `<_ as IntoFill>::Pixel` is the pixel type of the fill.
    - Associated type `<_ as IntoFill>::Fill` is the actual fill type.
    - `IntoFill` is implemented for all `P: Pixel` and turns into `draw::SolidColor<P>`
    - `IntoFill` is implemented for `LinearGradient` (see below) and turns into `gradient::LinearGradientFill<P>`
- Add support for gradients
  - Enabled with the `gradient` feature, which is enabled by default
  - New `LinearGradient` struct, which represents a linear gradient
    - `LinearGradientBlendMode` and `LinearGradientInterpolation` enums are re-exports from the `colorgrad` crate,
       which is used to configure the gradient's blending mode and interpolation.
- Add `Polygon::regular` method, which creates a regular polygon with the given amount of sides, center, and radius
  - This uses the `Polygon::regular_rotated` method, which is the same method, but you are able to specify the rotation
    of the polygon in radians.

### Linear gradient example
```rust
use ril::prelude::*;

fn main() -> ril::Result<()> {
    // Create a new 256x256 RGB image with a black background
    let mut image = Image::new(256, 256, Rgb::black());
    // Create the `LinearGradient` object
    let gradient = LinearGradient::new()
        // The gradient will be rotated 45 degrees
        .with_angle_degrees(45.0)
        // The first stop is at 0.0, and is red
        .with_color(Rgb::new(255, 0, 0))
        // The second stop is at 0.5, and is white
        .with_color(Rgb::new(255, 255, 255))
        // We can also specify color stop positions manually:
        // .with_color_at(0.5, Rgb::new(255, 255, 255)) 
        // ...  
        // The third stop is at 1.0, and is green
        .with_color(Rgb::new(0, 255, 0));
    
    // Fill a hexagon with the gradient and draw it to the image
    image.draw(&Polygon::regular(6, image.center(), 64).with_fill(gradient));
    // Save the image to a PNG file
    image.save_inferred("gradient_output.png")
}
```

#### Output
![image](https://user-images.githubusercontent.com/40323796/207496707-11541d75-d491-4061-88be-112813b86498.png)

## v0.8 (2022-11-30)
### Breaking changes
- `Paste` draw struct now stores images and masks by reference instead of by value. This is to prevent
  unnecessary cloning of large images and/or masks.
  - Paste now has two generic lifetime arguments: `Paste<'img, 'mask, _>`.
  - This also means that `Image::paste`, `Image::paste_with_mask`, and `Image::with` methods now take images and masks
    by reference instead of by value too.

### Other changes
- Add support for drawing lines and polygons using `Line` and `Polygon` draw entities
  - Drawing a line or polygon with rounded vertices and a non-centered border position results in undesired output as
    of now.
- Add new `static` feature. When enabled, this will statically link any native dependencies
- Add non-zero width/height assertions to image constructors

#### Bug fixes
- Fix GIF decoding bug for images with a global palette
- Fix conversion using `Pixel::from_arbitrary_palette` with dynamic pixels

## v0.7 (2022-11-22)
### Breaking changes
- `ImageSequence::first_frame` now returns `Option<&Frame>` instead of `&Frame`.
  - Also introduces new `first_frame_mut` and `first_frame[_mut]_unchecked` methods.

### Other changes
- Add crate-level support for image quantization
  - The new `quantize` feature enables the `color_quant` dependency for more complex quantization algorithms  
    This is enabled by default, mainly because `color_quant` appears to not pull any additional dependencies
  - `Quantizer` struct can handle direct quantization of raw pixel data
  - `Image::quantize` is a higher-level method that can quantize an image into a paletted image
  - Implement `From<Image<Rgb[a]>>` for `Image<PalettedRgb[a]>` which utlizes quantization
- Fix decoding bug for JPEG images with L pixels

## v0.6 (2022-11-21)
- Add WebP encoding and decoding support
- Add the `all-pure` crate feature that enables all feature except for `webp`
  - This is because WASM does not support WebP since the feature uses the native `libwebp`. (as of v0.6-dev)

## v0.5 (2022-11-18)
- Rework of pixel interface
  - Remove `PixelData` enum in place of more efficient `Pixel::BIT_DEPTH` and `Pixel::COLOR_TYPE` constants
    - Includes new `Pixel::color_type` method for dynamic pixels
    - `PixelData::from_raw` is now `Pixel::from_raw_parts`
  - Implement `Hash` for pixel types
  - `Pixel::Subpixel` associated type now has bounds `Copy + Into<u8>`
  - Most places that take `&mut Image` can now take `impl DerefMut<Target = Image>` instead (e.g. draw/text methods)
  - `Pixel::from_dynamic` can now do dynamic conversions between any pixel types
- Implement all `From<Image<_>>` for `Image<T>` as an alternative to `Image::convert::<T>`
- Implement paletted images
  - `Image::from_paletted_pixels` can create an image from raw paletted pixels
  - `Image::palette[_mut][_unchecked]` methods for accessing the image's palette
  - `Image::map_palette` for mapping the image's palette
  - `Image::flatten_palette` for converting a paletted image to a non-paletted image
  - New pixel trait `Paletted<'p>` where `'p` is the lifetime of the palette (usually owned by the parent `Image`)
  - New pixel types: `PalettedRgb` and `PalettedRgba`
  - `Pixel::Color` associated type is either `Self` for non-paletted pixels or the palette's pixel type for paletted pixels
  - `Pixel::from_arbitrary_palette` for converting any raw indexed pixel to the desired pixel type
  - `Pixel::from_raw_parts_paletted` is `Pixel::from_raw_parts` that accepts a palette
- Other QoL API improvements

## v0.4 (2022-08-12)
- `Image` construct method naming changes (this is also reflected for `ImageSequence`)
  - `Image::decode_from_bytes` is now `Image::from_reader`
  - `Image::decode_inferred_from_bytes` is now `Image::from_reader_inferred`
  - Add `Image::from_bytes[_inferred]` for decoding directly from any `impl AsRef<[u8]>`
    - Useful for using with `include_bytes!` macro
    - For `ImageSequence` this will only accept slices only (`&[u8]` instead of `impl AsRef<[u8]>`)
- Add a variety of colorops
  - `Image::brighten[ed]` will brighten the image by a given amount
  - `Image::darken[ed]` will darken the image by a given amount
  - `Image::hue_rotate[d]` will rotate the hue of the image by a given amount
- Add `Pixel::Subpixel` associated type, this is the type of the subpixel (e.g. `u8` for `Rgba`)
  - Add `Pixel::map_subpixels` for mapping the subpixels of a pixel
- Add `TrueColor` pixel trait, implemented for all `Pixels` that are convertable into `Rgb` or `Rgba`

## v0.3 (2022-08-11)
- Separate various encoding dependencies and other features into cargo features
- Add text rendering support

## v0.2.1 (2022-08-09)
- Various performance improvements

## v0.2.0 (2022-08-09)
- Add GIF en/decoding support
- Add JPEG en/decoding support
- Add support for `ImageSequence` and APNGs
- Switch encoders to use external crates

## v0.1.0
Initial release
