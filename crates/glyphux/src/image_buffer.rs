//! Distance fields straight into the [`image`] crate's buffers (feature `image`).
//!
//! The generators here are the ones at the root of this crate, with any
//! [`GenericImage`] as the destination: an `RgbImage`, an `Rgb32FImage`, or one glyph's place
//! in an atlas through `sub_image`.
//!
//! ```
//! use glyphux::*;
//! use image::{GenericImage, RgbImage};
//!
//! let mut shape = Shape::from_description("{ 0,0; 0,1; 1,1; 1,0; # }").unwrap();
//! shape.normalize();
//! edge_coloring_simple(&mut shape, DEFAULT_ANGLE_THRESHOLD, 0);
//! let transform = Transform::autoframe(shape.bounds(), 32, 32, 4.0).unwrap();
//!
//! let mut atlas = RgbImage::new(256, 256);
//! let mut cell = atlas.sub_image(64, 32, 32, 32);
//! image_buffer::generate_msdf(&mut *cell, &shape, &transform, &GeneratorConfig::default());
//! assert!(atlas.get_pixel(64 + 16, 32 + 16).0.iter().all(|&v| v > 127));
//! ```
//!
//! Fields are computed in `f32` and rounded once at the end, so an 8-bit image gets the same
//! bytes as [`Bitmap::to_u8`]. A [`Bitmap`] also converts to an `f32` image and back without
//! copying: `Rgb32FImage::from(bitmap)`.

use ::image::{GenericImage, ImageBuffer, Luma, Pixel, Primitive, Rgb, Rgba};

use crate::bitmap::{Bitmap, float_to_byte};
use crate::generate::GeneratorConfig;
use crate::shape::Shape;
use crate::transform::Transform;

/// A number an image stores per channel: `u8`, `u16` or `f32`.
pub trait Sample: Primitive {
    /// Integers hold 0 to 1 as their whole range, clamped and rounded; `f32` keeps the value.
    fn from_field(value: f32) -> Self;
}

impl Sample for u8 {
    fn from_field(value: f32) -> Self {
        float_to_byte(value)
    }
}

impl Sample for u16 {
    fn from_field(value: f32) -> Self {
        // As for bytes, exact halves round down. The cast clamps.
        (f64::from(value) * 65535.0 - 0.5).ceil() as u16
    }
}

impl Sample for f32 {
    fn from_field(value: f32) -> Self {
        value
    }
}

/// A pixel that holds a field of `N` channels: [`Luma`] one, [`Rgb`] three, [`Rgba`] four.
pub trait FieldPixel<const N: usize>: Pixel {
    fn from_field(texel: &[f32; N]) -> Self;
}

impl<S: Sample> FieldPixel<1> for Luma<S> {
    fn from_field(texel: &[f32; 1]) -> Self {
        Luma(texel.map(S::from_field))
    }
}

impl<S: Sample> FieldPixel<3> for Rgb<S>
where
    Rgb<S>: Pixel,
{
    fn from_field(texel: &[f32; 3]) -> Self {
        Rgb(texel.map(S::from_field))
    }
}

impl<S: Sample> FieldPixel<4> for Rgba<S>
where
    Rgba<S>: Pixel,
{
    fn from_field(texel: &[f32; 4]) -> Self {
        Rgba(texel.map(S::from_field))
    }
}

impl<const N: usize> Bitmap<N> {
    /// Writes the field into an image of the same size.
    ///
    /// # Panics
    /// If the sizes differ.
    pub fn write_to<I>(&self, dest: &mut I)
    where
        I: GenericImage,
        I::Pixel: FieldPixel<N>,
    {
        assert_eq!(
            (self.width(), self.height()),
            dest.dimensions(),
            "the image has another size than the field"
        );
        for y in 0..self.height() {
            for x in 0..self.width() {
                dest.put_pixel(x, y, I::Pixel::from_field(self.pixel(x, y)));
            }
        }
    }
}

macro_rules! generators {
    ($($(#[$doc:meta])* $name:ident: $n:literal, $pixel:ident;)*) => {$(
        $(#[$doc])*
        ///
        /// The field gets the size of `dest`.
        pub fn $name<S: Sample>(
            dest: &mut impl GenericImage<Pixel = $pixel<S>>,
            shape: &Shape,
            transform: &Transform,
            config: &GeneratorConfig,
        ) where
            $pixel<S>: FieldPixel<$n>,
        {
            let mut field = Bitmap::<$n>::new(dest.width(), dest.height());
            crate::generate::$name(&mut field, shape, transform, config);
            field.write_to(dest);
        }
    )*};
}

generators! {
    /// [`generate_sdf`](crate::generate_sdf) into a grayscale image.
    generate_sdf: 1, Luma;
    /// [`generate_psdf`](crate::generate_psdf) into a grayscale image.
    generate_psdf: 1, Luma;
    /// [`generate_msdf`](crate::generate_msdf) into an RGB image. The shape must be colored.
    generate_msdf: 3, Rgb;
    /// [`generate_mtsdf`](crate::generate_mtsdf) into an RGBA image. The shape must be colored.
    generate_mtsdf: 4, Rgba;
}

macro_rules! conversions {
    ($($n:literal: $pixel:ident),*) => {$(
        impl From<Bitmap<$n>> for ImageBuffer<$pixel<f32>, Vec<f32>> {
            fn from(field: Bitmap<$n>) -> Self {
                let (width, height) = (field.width(), field.height());
                ImageBuffer::from_raw(width, height, field.into_data()).expect("a bitmap has all its texels")
            }
        }

        impl From<ImageBuffer<$pixel<f32>, Vec<f32>>> for Bitmap<$n> {
            fn from(image: ImageBuffer<$pixel<f32>, Vec<f32>>) -> Self {
                let (width, height) = image.dimensions();
                let mut data = image.into_raw();
                // An image may have more memory than it has pixels.
                data.truncate(width as usize * height as usize * $n);
                Bitmap::from_data(width, height, data)
            }
        }
    )*};
}

conversions!(1: Luma, 3: Rgb, 4: Rgba);
