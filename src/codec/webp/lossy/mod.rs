//! The lossy variant of WebP, which consists of a single frame of a VP8 video.

mod arithmetic;
mod decode;
mod filter;
mod predict;
mod tables;
mod yuv;

pub use decode::{decode, read_size};
