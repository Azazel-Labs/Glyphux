//! Input (shape description, SVG, fonts) and output (PNG, BMP, FL32, raw, text) formats.

#[cfg(feature = "font")]
pub(crate) mod emjc;
pub mod image;
#[cfg(feature = "font")]
mod lzfse;
#[cfg(any(feature = "font", feature = "skrifa"))]
mod outline;
pub mod png;
pub(crate) mod png_decode;
pub mod shapedesc;
pub mod svg;

#[cfg(feature = "font")]
pub mod font;
#[cfg(feature = "skrifa")]
pub mod skrifa;

pub use image::{ImageFormat, save, save_bmp, save_fl32, save_png};
pub use png_decode::{MAX_PNG_SIDE, decode_png};
