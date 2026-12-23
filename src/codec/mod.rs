//! Encoders and decoders for the bitstreams of image formats, which only operate on bytes.
//!
//! Everything in here is private. The interface for these is in [`encodings`][crate::encodings], which
//! handles converting from and to pixels.

// Bitstreams are full of integers which are known to fit, and of short names that are used by their
// specifications. Forcing functions to be inlined was measured to be faster wherever that is done.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::decimal_bitwise_operands,
    clippy::inline_always,
    clippy::items_after_statements,
    clippy::large_stack_arrays,
    clippy::many_single_char_names,
    clippy::precedence,
    clippy::similar_names,
    clippy::elidable_lifetime_names,
    clippy::if_not_else,
    clippy::useless_let_if_seq,
    clippy::while_let_loop,
    clippy::suboptimal_flops, // `mul_add` is slow without hardware support for it
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref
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

/// Returns how many bytes are the same at the start of two slices of the same length.
#[cfg(any(feature = "png", feature = "webp"))]
#[inline(always)]
pub fn matching_bytes(a: &[u8], b: &[u8]) -> usize {
    const LANES: usize = 32;

    let mut length = 0;
    for (a, b) in a.chunks_exact(LANES).zip(b.chunks_exact(LANES)) {
        let word = |bytes: &[u8], i: usize| {
            u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().unwrap())
        };
        let differences: [u64; LANES / 8] = std::array::from_fn(|i| word(a, i) ^ word(b, i));
        if differences.iter().fold(0, |all, word| all | word) != 0 {
            // Where the difference is cannot be predicted, so this avoids any branches
            let mut first = 0;
            for (i, word) in differences.into_iter().enumerate().rev() {
                let here = i * 8 + word.trailing_zeros() as usize / 8;
                first = if word != 0 { here } else { first };
            }
            return length + first;
        }
        length += LANES;
    }
    length
        + a[length..]
            .iter()
            .zip(&b[length..])
            .take_while(|(a, b)| a == b)
            .count()
}
