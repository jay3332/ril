<h1 align="center" id="ril">
  <a href="https://jay3332.tech/projects/ril">ril</a>
</h1>
<p align="center">
  <sup>
    <b>R</b>ust <b>I</b>maging <b>L</b>ibrary: A performant and high-level Rust imaging crate.
    <br>
    <a href="https://docs.rs/ril"><b>Documentation</b></a> •
    <a href="https://crates.io/crates/ril"><b>Crates.io</b></a> •
    <a href="https://discord.gg/FqtZ6akWpd"><b>Discord</b></a>
  </sup>
</p>

## ril v0.10 has been published to crates.io!
This is the biggest release since the beginning of ril and includes a lot of breaking changes.

### Notable Additions:
- Major refactor of `Encoder` trait
- Support for lazy image sequence encoding
- Tile resize
- Radial and conic gradients

### [See the changelog](https://github.com/jay3332/ril/blob/main/CHANGELOG.md) for more information.

## What's this?
RIL (Rust Imaging Library) is a Rust crate designed to provide an easy-to-use, high-level interface
around image processing in Rust. Image and animation processing has never been
this easy before, and it's hard to find a good crate for it.

RIL was designed not only for static single-frame images in mind, but also for
animated images such as GIFs or APNGs that have multiple frames. RIL provides a
streamlined API for this.

Even better, benchmarks prove that RIL, even with its high-level interface, is as
performant and usually even faster than leading imaging crates such as `image-rs`. See
[benchmarks](#benchmarks) for more information.

## Features
- Support for encoding from/decoding to a wide range of image formats
- Variety of image processing and manipulation operations, including drawing
- Common filters such as blurs, sharpening, and edge detection, and support for custom convolutions
- Views, which allow for using any of these on only a part of an image without copying it
- Robust support for animated images such as GIFs via FrameIterator and ImageSequence
  - See [Animated Image Support](#animated-image-support) for more information.
- Robust and performant support for fonts and text rendering
  - See [Rendering Text](#rendering-text) for more information.
- A streamlined front-facing interface

## Support
⚠ This crate is a work in progress

By the first stable release, we plan to support the following image encodings:

| Encoding Format | Current Status    |
|-----------------|-------------------|
| PNG/APNG        | Supported         |
| JPEG            | Supported         |
| GIF             | Supported         |
| WebP            | Supported         |
| BMP             | Not yet supported |
| TIFF            | Not yet supported |

Additionally, we also plan to support the following pixel formats:

| Pixel Format                           | Current Status                 |
|----------------------------------------|--------------------------------|
| RGB8                                   | Supported as `Rgb`             |
| RGBA8                                  | Supported as `Rgba`            |
| L8 (luminance/grayscale)               | Supported as `Luma`            |
| LA8 (luminance + alpha)                | Not yet supported              |
| 1 (single-bit pixel, equivalent to L1) | Supported as `BitPixel`        |
| Indexed RGB8 (palette)                 | Supported as `Paletted8<Rgb>`  |
| Indexed RGBA8 (palette)                | Supported as `Paletted8<Rgba>` |

16-bit pixel formats are currently downscaled to 8-bits. We do plan to
have actual support 16-bit pixel formats in the future.

## Requirements
MSRV (Minimum Supported Rust Version) is v1.83.0.

## Installation
Add the following to your `Cargo.toml` dependencies:
```toml
ril = { version = "0", features = ["all"] }
```

Or, you can run `cargo add ril --features=all`.

The above enables all features. See [Cargo Features](#cargo-features) for more information on how you can
tune these features to reduce dependencies.

## Benchmarks

### Decode GIF + Invert each frame + Encode GIF (600x600, 77 frames)
Performed locally (10-cores) ([Source](https://github.com/jay3332/ril/blob/main/benches/invert_comparison.rs))

| Benchmark                                     | Time (average of runs in 10 seconds, lower is better) |
|-----------------------------------------------|-------------------------------------------------------|
| ril (combinator)                              | 331.87 ms                                             |
| ril (for-loop)                                | 330.76 ms                                             |
| image-rs 0.25 (low-level GIF en/decoder)      | 771.59 ms                                             |
| Python, wand (ImageMagick, measured in 2022)  | 1049.09 ms                                            |

### Rasterize and render text (Inter font, 20px, 1715 glyphs)
Performed locally (10-cores) ([Source](https://github.com/jay3332/ril/blob/main/benches/text_comparison.rs))

| Benchmark                                     | Time (average of runs in 10 seconds, lower is better) |
|-----------------------------------------------|-------------------------------------------------------|
| ril                                           | 1.3841 ms                                             |
| image-rs 0.25 + imageproc 0.27                | 3.3251 ms                                             |

### Decode and encode images (photo, 640x480)
Performed on a shared x86-64 server with AVX2, alternating between both libraries after each run
([Source of a similar benchmark](https://github.com/jay3332/ril/blob/main/benches/codec_comparison.rs))

| Benchmark (median, lower is better) | ril      | image-rs 0.25 | Speedup |
|-------------------------------------|----------|---------------|---------|
| Decode PNG                          | 2.89 ms  | 3.22 ms       | 1.1x    |
| Encode PNG                          | 2.95 ms  | 3.66 ms       | 1.2x    |
| Decode JPEG                         | 1.46 ms  | 1.55 ms       | 1.1x    |
| Encode JPEG                         | 2.48 ms  | 10.34 ms      | 4.2x    |
| Decode GIF                          | 0.86 ms  | 2.65 ms       | 3.1x    |
| Encode GIF                          | 21.79 ms | 391.92 ms     | 18.0x   |
| Decode WebP (lossy)                 | 3.38 ms  | 7.52 ms       | 2.2x    |
| Encode WebP (lossy)                 | 17.33 ms | not supported |         |
| Decode WebP (lossless)              | 3.36 ms  | 6.45 ms       | 1.9x    |
| Encode WebP (lossless, quality 0)   | 3.37 ms  | 4.50 ms       | 1.3x    |

PNGs of text and screenshots are also encoded about 1.2x faster than with image-rs, while being 30-55% smaller. Tiny
images that are not much larger than an icon can take slightly longer instead.

## Cargo Features
RIL depends on a few other crates for certain features. All image encodings are implemented by RIL itself.
By default RIL comes without any image encodings, but with the `text`, `resize`, `quantize`, and `gradient` features.

You can use the `all` feature to enable all features, including encoding features. This enables the widest range of
image format support, but adds dependencies you may not need.

There is a feature for each image encoding, none of which have any dependencies:

| Encoding     | Feature | Default? |
|--------------|---------|----------|
| PNG and APNG | `png`   | no       |
| JPEG         | `jpeg`  | no       |
| GIF          | `gif`   | no       |
| WebP         | `webp`  | no       |

Other features:

| Description                                                                            | Feature      | Dependencies        | Default? |
|----------------------------------------------------------------------------------------|--------------|---------------------|----------|
| Font/Text Rendering                                                                    | `text`       | `fontdue`           | yes      |
| Image Resizing                                                                         | `resize`     | `fast_image_resize` | yes      |
| Color Quantization                                                                     | `quantize`   |                     | yes      |
| Gradients                                                                              | `gradient`   | `colorgrad`         | yes      |
| Enable all features,<br/> including all encoding features                              | `all`        |                     | no       |

### WebAssembly support
All features are written in pure Rust, and work on WebAssembly targets such as `wasm32-unknown-unknown` and
`wasm32-wasip1`. There is no file system on the former, so use methods such as `Image::from_bytes` and `Image::encode`
instead of `Image::open` and `Image::save`.

## Examples

#### Open an image, invert it, and then save it:
```rust
use ril::prelude::*;

fn main() -> ril::Result<()> {
    let image = !Image::open("sample.png")?; // notice the `!` operator
    image.save_inferred("inverted.png")?;
    
    Ok(())
}
```

or, why not use method chaining?
```rust
Image::open("sample.png")?
    .not()  // std::ops::Not trait
    .save_inferred("inverted.png")?;
```

#### Create a new black image, open the sample image, and paste it on top of the black image:
```rust
let mut image = Image::new(600, 600, Rgb::black());
image.paste(100, 100, &Image::open("sample.png")?);
image.save_inferred("sample_on_black.png")?;
```

you can still use method chaining, but this accesses a lower level interface:
```rust
Image::new(600, 600, Rgb::black())
    .with(&Paste::new(&Image::open("sample.png")?).with_position(100, 100))
    .save_inferred("sample_on_black.png")?;
```

#### Open an image and mask it to a circle:
```rust
let mut image = Image::<Rgba>::open("sample.png")?;
let (width, height) = image.dimensions();

let ellipse =
    Ellipse::from_bounding_box(0, 0, width, height).with_fill(Luma(255));

let mut mask = Image::new(width, height, Luma(0));
mask.draw(&ellipse);

image.mask_alpha(&mask);
image.save_inferred("sample_circle.png")?;
```

### Animated Image Support
RIL supports high-level encoding, decoding, and processing of animated images of any format,
such as GIF or APNGs.

Animated images can be lazily decoded. This means you can process the frames of an animated image
one by one as each frame is decoded. This can lead to huge performance and memory gains when compared to 
decoding all frames at once, processing those frames individually, and then encoding the image back to a file.

For lazy animated image decoding, the `FrameIterator` trait is used as a high-level iterator interface
to iterate through all frames of an animated image, lazily. These implement `Iterator<Item = Frame<_>>`.

For times when you need to collect all frames of an image, `ImageSequence` is used as a high-level
interface around a sequence of images. This can hold extra metadata about the animation such as loop count.

#### Open an animated image and invert each frame as they are decoded, then saving them:

```rust
let mut output = ImageSequence::<Rgba>::new();

// ImageSequence::open is lazy
for frame in ImageSequence::<Rgba>::open("sample.gif")? {
    let frame = frame?;
    frame.invert();
    output.push(frame);

    // or...
    output.push_frame(!frame?);
}

output.save_inferred("inverted.gif")?;
```

#### Or, how about we encode each frame immediately without storing them in memory?
```rust
let mut stream = ImageSequence::<Rgba>::open("sample.gif")?;

// Use the first frame to initialize the encoder
let mut output = File::create("inverted.gif")?;
let first_frame = stream.next().unwrap()?;
let mut encoder = GifEncoder::new(&mut output, &first_frame)?;

// Then, write the first frame into the GIF
encoder.add_frame(&first_frame)?;

// Now, invert each frame and write it into the GIF
for frame in stream {
    encoder.add_frame(&!frame?)?;
}
```

#### Open an animated image and save each frame into a separate PNG image as they are decoded:
```rust
ImageSequence::<Rgba>::open("sample.gif")?
    .enumerate()
    .for_each(|(idx, frame)| {
        frame
            .unwrap()
            .save_inferred(format!("frames/{}.png", idx))
            .unwrap();
    });
```

Additionally, `Frame`s house `Image`s, but they are not `Image`s themselves. However, `Frame`s are able
to dereference into `Image`s, so calling image methods on frames will seem transparent.

### Rendering Text
RIL provides a streamlined interface for rendering text.

There are two ways to render text: with a `TextSegment` or with a `TextLayout`. A `TextSegment`
is faster and more lightweight than a `TextLayout` (and it's cloneable, unlike `TextLayout`), but
lacks many of the features of a `TextLayout`.

A `TextSegment` supports only one font and either represents a segment in a `TextLayout`, or it can
be directly rendered more efficiently than a `TextLayout`. You should only use `TextLayout` if you 
need what `TextSegment` can't provide.

`TextLayout`s support anchor-style text-alignment, and can be used to render text with multiple fonts
and styles, such as different sizes or colors. It also provides the ability to grab the dimensions
of the text before rendering such as width and height. `TextSegment` cannot do this.

#### Render text with a `TextSegment`:
```rust
let mut image = Image::new(512, 256, Rgb::black());
// Open the font at the given path. You can try using `Font::from_bytes` along with the `include_bytes!` macro
// since fonts can usually be statically loaded.
let font = Font::open(
    "Arial.ttf",
    // Do note that the following is a specified optimal size
    // and not a fixed size for the font. It specifies what size
    // to optimize rasterizing for. You do not have to load the same
    // font multiple times for different sizes.
    36.0,
)?;

let text = TextSegment::new(&font, "Hello, world", Rgb::white())
    .with_position(20, 20);

image.draw(&text);
image.save_inferred("text.png")?;
```

#### Render text in the center of the image with a `TextLayout`:
```rust
let mut image = Image::new(512, 256, Rgb::black());
let font = Font::open("Arial.ttf", 36.0)?;
let bold = Font::open("Arial Bold.ttf", 36.0)?;

let (x, y) = image.center();
let layout = TextLayout::new()
    .centered() // Shorthand for centering horizontally and vertically
    .with_wrap(image.width(), WrapStyle::Word) // RIL supports word wrapping
    .with_position(x, y) // Position the anchor (which is the center) at the center of the image
    .with_segment(&TextSegment::new(&font, "Here is some ", Rgb::white()))
    .with_segment(&TextSegment::new(&bold, "bold ", Rgb::white()))
    .with_segment(&TextSegment::new(&font, "text.", Rgb::white()));

image.draw(&layout);
```

## Contributing
See [CONTRIBUTING.md](https://github.com/jay3332/ril/blob/main/CONTRIBUTING.md) for more information.
