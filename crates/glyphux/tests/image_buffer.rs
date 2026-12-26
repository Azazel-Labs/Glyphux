//! Fields in the `image` crate's buffers hold what the bitmaps hold.

use glyphux::*;
use image::{GenericImage, GrayImage, ImageBuffer, Luma, Rgb, Rgb32FImage, RgbImage, Rgba, Rgba32FImage, RgbaImage};

/// Wider than tall, and different in every corner, so that a mixed up axis shows.
const SIZE: (u32, u32) = (41, 27);

fn shape() -> (Shape, Transform) {
    let mut shape = Shape::from_description("{ 0,0; 0,1; 0.5,1.5; 2,1; 1.6,0; # }").unwrap();
    shape.normalize();
    edge_coloring_simple(&mut shape, DEFAULT_ANGLE_THRESHOLD, 0);
    let transform = Transform::autoframe(shape.bounds(), SIZE.0, SIZE.1, 4.0).unwrap();
    (shape, transform)
}

#[test]
fn images_hold_the_same_fields_as_bitmaps() {
    let (shape, transform) = shape();
    let config = GeneratorConfig::default();

    let mut field = Bitmap::<1>::new(SIZE.0, SIZE.1);
    let mut gray = GrayImage::new(SIZE.0, SIZE.1);
    generate_sdf(&mut field, &shape, &transform, &config);
    image_buffer::generate_sdf(&mut gray, &shape, &transform, &config);
    assert_eq!(gray.into_raw(), field.to_u8());
    let mut gray = ImageBuffer::<Luma<f32>, Vec<f32>>::new(SIZE.0, SIZE.1);
    generate_psdf(&mut field, &shape, &transform, &config);
    image_buffer::generate_psdf(&mut gray, &shape, &transform, &config);
    assert_eq!(gray.into_raw(), field.data());

    let mut field = Bitmap::<3>::new(SIZE.0, SIZE.1);
    let mut rgb = RgbImage::new(SIZE.0, SIZE.1);
    generate_msdf(&mut field, &shape, &transform, &config);
    image_buffer::generate_msdf(&mut rgb, &shape, &transform, &config);
    assert_eq!(rgb.into_raw(), field.to_u8());

    let mut field = Bitmap::<4>::new(SIZE.0, SIZE.1);
    let mut rgba = RgbaImage::new(SIZE.0, SIZE.1);
    generate_mtsdf(&mut field, &shape, &transform, &config);
    image_buffer::generate_mtsdf(&mut rgba, &shape, &transform, &config);
    assert_eq!(rgba.into_raw(), field.to_u8());
}

/// A glyph's place in an atlas gets the field, and nothing around it changes.
#[test]
fn part_of_an_image_takes_a_field() {
    let (shape, transform) = shape();
    let config = GeneratorConfig::default();
    let mut field = Bitmap::<3>::new(SIZE.0, SIZE.1);
    generate_msdf(&mut field, &shape, &transform, &config);

    let (left, top) = (13, 5);
    let around = Rgb([1u16, 2, 3]);
    let mut atlas = ImageBuffer::from_pixel(80, 50, around);
    image_buffer::generate_msdf(
        &mut *atlas.sub_image(left, top, SIZE.0, SIZE.1),
        &shape,
        &transform,
        &config,
    );
    for (x, y, pixel) in atlas.enumerate_pixels() {
        let inside = (left..left + SIZE.0).contains(&x) && (top..top + SIZE.1).contains(&y);
        if inside {
            for (&got, &want) in pixel.0.iter().zip(field.pixel(x - left, y - top)) {
                assert!((f32::from(got) / 65535.0 - want.clamp(0.0, 1.0)).abs() < 1.0 / 65535.0);
            }
        } else {
            assert_eq!(*pixel, around, "{x}, {y}");
        }
    }
}

#[test]
fn values_outside_the_range_clamp() {
    let field = Bitmap::<1>::from_data(5, 1, vec![-0.5, 0.0, 0.5, 1.0, 1.5]);
    let mut bytes = GrayImage::new(5, 1);
    field.write_to(&mut bytes);
    assert_eq!(bytes.into_raw(), [0, 0, 127, 255, 255]);
    let mut words = ImageBuffer::<Luma<u16>, Vec<u16>>::new(5, 1);
    field.write_to(&mut words);
    assert_eq!(words.into_raw(), [0, 0, 32767, 65535, 65535]);
    let mut floats = ImageBuffer::<Luma<f32>, Vec<f32>>::new(5, 1);
    field.write_to(&mut floats);
    assert_eq!(floats.into_raw(), field.data());
}

/// There and back, in the same memory.
#[test]
fn float_images_and_bitmaps_are_the_same_data() {
    let field = Bitmap::<4>::from_data(2, 3, (0..24).map(|i| i as f32).collect());
    let memory = field.data().as_ptr();
    let image = Rgba32FImage::from(field.clone());
    assert_eq!(image.dimensions(), (2, 3));
    assert_eq!(*image.get_pixel(1, 2), Rgba([20.0, 21.0, 22.0, 23.0]));
    assert_eq!(Bitmap::<4>::from(image), field);
    let image = Rgba32FImage::from(field);
    assert_eq!(image.as_raw().as_ptr(), memory);

    // An image in a longer vector than it needs.
    let image = Rgb32FImage::from_raw(1, 1, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
    assert_eq!(Bitmap::<3>::from(image).data(), [1.0, 2.0, 3.0]);
}

#[test]
#[should_panic(expected = "another size")]
fn another_size_is_refused() {
    Bitmap::<3>::new(4, 4).write_to(&mut RgbImage::new(4, 5));
}
