//! Encoders and decoders for the bitstreams of image formats, which only operate on bytes.
//!
//! Everything in here is private. The interface for these is in [`encodings`][crate::encodings], which
//! handles converting from and to pixels.

// Bitstreams are full of integers which are known to fit, and of short names that are used by their
// specifications
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::similar_names
)]

#[cfg(any(feature = "png", feature = "webp"))]
pub mod bits;
#[cfg(feature = "png")]
pub mod checksum;
#[cfg(feature = "png")]
pub mod deflate;
#[cfg(feature = "gif")]
pub mod gif;
#[cfg(any(feature = "png", feature = "webp"))]
pub mod huffman;
#[cfg(feature = "png")]
pub mod inflate;
#[cfg(feature = "jpeg")]
pub mod jpeg;
#[cfg(feature = "gif")]
pub mod lzw;
#[cfg(feature = "png")]
pub mod png;
#[cfg(any(feature = "png", feature = "jpeg", feature = "webp"))]
pub mod simd;
#[cfg(feature = "png")]
pub mod unfilter;
#[cfg(feature = "webp")]
pub mod webp;

/// The reason why data could not be decoded.
pub type DecodeResult<T> = Result<T, &'static str>;
