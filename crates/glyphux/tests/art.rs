#![cfg(feature = "font")]
//! Color artwork: COLR shapes and pictures in fonts, drawn to pixels.

#[path = "support/sfnt.rs"]
mod sfnt;

use glyphux::color::{
    Affine, ArtPaint, ArtStep, ColorArt, ColorError, ColorImage, ColorLine, ColorShapes, ColorStop, Extend,
    FontPalette, PaletteUse,
};
use glyphux::io::font::ttf_parser::colr::CompositeMode;
use glyphux::io::font::{Font, FontScaling};
use glyphux::io::png::encode_png;
use glyphux::{Bounds, Shape, Vec2};
use sfnt::{sfnt, words};

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// The pixel `x`, `y` from the glyph's origin, y down; clear outside the image.
fn pixel(i: &ColorImage, x: i32, y: i32) -> [u8; 4] {
    let (x, y) = (x - i.x, y - i.y);
    if x < 0 || y < 0 || x >= i.width as i32 || y >= i.height as i32 {
        return [0; 4];
    }
    let at = (y as usize * i.width as usize + x as usize) * 4;
    i.rgba[at..at + 4].try_into().unwrap()
}

fn close(got: [u8; 4], want: [u8; 4]) {
    assert!(
        got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2),
        "{got:?}, not {want:?}"
    );
}

fn rect(l: f64, b: f64, r: f64, t: f64) -> ArtStep {
    ArtStep::PushClip(Shape::from_description(&format!("{{ {l},{b}; {r},{b}; {r},{t}; {l},{t}; # }}")).unwrap())
}

/// Steps drawn over the whole em, 10 pixels a side.
fn draw(steps: Vec<ArtStep>) -> ColorImage {
    let shapes = ColorShapes {
        steps,
        bounds: Bounds {
            left: 0.0,
            bottom: 0.0,
            right: 1.0,
            top: 1.0,
        },
        uses_foreground: false,
    };
    ColorArt::Shapes(shapes).render(10.0, 0.0).unwrap()
}

fn red_to_blue() -> ColorLine {
    let stop = |offset, color| ColorStop { offset, color };
    ColorLine {
        stops: vec![stop(0.0, RED), stop(1.0, BLUE)],
        extend: Extend::Pad,
    }
}

#[test]
fn clips_cut_each_other_and_cover_part_of_a_pixel() {
    let i = draw(vec![
        rect(0.0, 0.0, 0.55, 1.0),
        rect(0.2, 0.0, 1.0, 1.0),
        ArtStep::Fill(ArtPaint::Solid(RED)),
        ArtStep::PopClip,
        ArtStep::PopClip,
    ]);
    assert_eq!((i.x, i.y, i.width, i.height), (0, -10, 10, 10));
    for y in [-10, -5, -1] {
        assert_eq!(pixel(&i, 1, y), [0; 4]);
        assert_eq!(pixel(&i, 2, y), [255, 0, 0, 255]);
        close(pixel(&i, 5, y), [128, 0, 0, 128]);
        assert_eq!(pixel(&i, 6, y), [0; 4]);
    }
}

#[test]
fn slanted_and_curved_edges_cover_their_area() {
    for text in [
        // A triangle and a leaf over it, both past the image's sides.
        "{ -2,0; 3,0; 0.4,0.97; # }",
        "{ 0.1,0.1; (-0.8,0.6); 0.9,0.9; (1.7,0.2); # }",
        "{ 0.1,0.1; (0.1,0.7; 0.4,0.95); 0.9,0.9; (0.7,0.3); # }",
    ] {
        let shape = Shape::from_description(text).unwrap();
        let i = draw(vec![
            ArtStep::PushClip(shape.clone()),
            ArtStep::Fill(ArtPaint::Solid(RED)),
            ArtStep::PopClip,
        ]);
        for y in 0..10 {
            for x in 0..10 {
                let inside = (0..1024)
                    .filter(|k| {
                        let p = Vec2::new(
                            (f64::from(x) + (f64::from(k % 32) + 0.5) / 32.0) / 10.0,
                            (f64::from(y) + (f64::from(k / 32) + 0.5) / 32.0) / 10.0,
                        );
                        shape.contains(p, glyphux::FillRule::NonZero)
                    })
                    .count();
                let got = f64::from(pixel(&i, x, -y - 1)[3]) / 255.0;
                let want = inside as f64 / 1024.0;
                assert!((got - want).abs() < 0.05, "{text} at {x}, {y}: {got}, not {want}");
            }
        }
    }
}

#[test]
fn groups_blend_whole_and_ignore_the_clips_around_them_inside() {
    // A square of half red, cut to where a second one is: the mask a source-in group makes.
    let i = draw(vec![
        rect(0.0, 0.0, 1.0, 1.0),
        ArtStep::PushGroup(CompositeMode::SourceOver),
        rect(0.0, 0.0, 0.5, 1.0),
        ArtStep::Fill(ArtPaint::Solid([0.0, 0.0, 0.0, 0.5])),
        ArtStep::PopClip,
        ArtStep::PushGroup(CompositeMode::SourceIn),
        rect(0.2, 0.0, 1.0, 1.0),
        ArtStep::Fill(ArtPaint::Solid(RED)),
        ArtStep::PopClip,
        ArtStep::PopGroup,
        ArtStep::PopGroup,
        ArtStep::PopClip,
    ]);
    assert_eq!(pixel(&i, 0, -5), [0; 4]);
    close(pixel(&i, 3, -5), [128, 0, 0, 128]);
    assert_eq!(pixel(&i, 7, -5), [0; 4]);
}

#[test]
fn gradients() {
    let at = |p: &ArtPaint, x: f64, y: f64| p.evaluate(Vec2::new(x, y)).map(|v| (v * 255.0).round() as u8);
    // Between a point and a circle beside it: a cone, clear outside.
    let cone = ArtPaint::Radial {
        inverse: Affine::IDENTITY,
        center: [Vec2::new(0.0, 0.0), Vec2::new(4.0, 0.0)],
        radius: [0.0, 1.0],
        line: red_to_blue(),
    };
    close(at(&cone, 1.5, 0.0), [128, 0, 127, 255]);
    close(at(&cone, 40.0, 0.0), [0, 0, 255, 255]);
    close(at(&cone, 0.0, 1.0), [0; 4]);
    close(at(&cone, -1.0, 0.0), [0; 4]);
    // Circles of one size: a band.
    let band = ArtPaint::Radial {
        inverse: Affine::IDENTITY,
        center: [Vec2::new(0.0, 0.0), Vec2::new(4.0, 0.0)],
        radius: [1.0, 1.0],
        line: red_to_blue(),
    };
    close(at(&band, 1.0, 0.0), [128, 0, 127, 255]);
    close(at(&band, 3.0, 1.1), [0; 4]);
    // A quarter turn from the right to the top.
    let sweep = ArtPaint::Sweep {
        inverse: Affine::IDENTITY,
        center: Vec2::ZERO,
        angle: [0.0, 90.0],
        line: red_to_blue(),
    };
    close(at(&sweep, 1.0, 1.0), [128, 0, 127, 255]);
    close(at(&sweep, -1.0, 0.0), [0, 0, 255, 255]);
}

#[test]
fn real_colr_fonts() {
    let load = |data: &'static [u8], c: char| {
        let font = Font::from_bytes(data, 0, FontScaling::EmNormalized).unwrap();
        assert!(font.has_color());
        font.color_art(font.glyph_index(c).unwrap(), 0, [0, 0, 0, 255]).unwrap()
    };
    let noto = include_bytes!("assets/Noto-COLRv1-Subset.ttf");
    let twemoji = include_bytes!("assets/Twemoji-Subset.ttf");
    // The grinning face: yellow with dark eyes and white teeth.
    let face = load(noto, '\u{1f600}');
    assert!(!face.uses_foreground());
    let i = face.render(100.0, 0.0).unwrap();
    let count = |f: fn(&[u8]) -> bool| i.rgba.chunks(4).filter(|c| f(c)).count();
    assert!(count(|c| c[0] > 230 && c[1] > 150 && c[2] < 120) > 4000);
    assert!(count(|c| c[3] == 255 && c[0] < 110) > 200);
    assert!(count(|c| c[0] > 240 && c[1] > 240 && c[2] > 240) > 200);
    assert_eq!(pixel(&i, i.x, i.y), [0; 4]);
    for (data, c) in [(&noto[..], '\u{1f525}'), (noto, '\u{1f916}'), (twemoji, '\u{1f916}')] {
        let i = load(data, c).render(40.0, 0.0).unwrap();
        let solid = i.rgba.chunks(4).filter(|c| c[3] == 255).count();
        assert!(solid > 300 && i.width < 60 && i.height < 60, "{c}: {solid} in {i:?}");
    }
    // As a picture, the same pixels at its size.
    let picture = ColorArt::Picture(face.to_picture(100.0).unwrap());
    let again = picture.render(100.0, 0.0).unwrap();
    assert_eq!(
        (again.x, again.y, again.width, again.height),
        (i.x, i.y, i.width, i.height)
    );
    assert!(again.rgba.iter().zip(&i.rgba).all(|(a, b)| a.abs_diff(*b) <= 1));
    // Leaning moves each row by its own height.
    let (up, lean) = (face.render(50.0, 0.0).unwrap(), face.render(50.0, 0.25).unwrap());
    assert!(lean.width > up.width + 8 && lean.height == up.height);
}

/// A font whose glyph 1 is `png`, `at` its bottom left corner, in a strike of 20 pixels an em. Glyph 0 has none.
fn picture_font(table: &str, png: &[u8], at: [i8; 2]) -> Vec<u8> {
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    let base = |mut tables: Vec<(&'static [u8; 4], Vec<u8>)>| {
        tables.extend([
            (b"head", head.clone()),
            (b"hhea", vec![0; 36]),
            (b"maxp", vec![0, 0, 0x50, 0, 0, 2]),
        ]);
        tables
    };
    let len = png.len() as i32;
    if table == "sbix" {
        // One strike, 12 bytes in: its size, where the three glyphs' data starts, and the data.
        let mut sbix = words(&[1, 1, 0, 1, 0, 12, 20, 72, 0, 16, 0, 16, 0, 24 + len]);
        sbix.extend(words(&[i32::from(at[0]), i32::from(at[1])]));
        sbix.extend(if png.starts_with(b"emj1") { b"emjc" } else { b"png " });
        sbix.extend(png);
        let mut tables = base(vec![]);
        tables.push((b"sbix", sbix));
        return sfnt(&tables);
    }
    // One size, of one run of glyphs, whose data is in format 17: small metrics, a length, a PNG.
    let mut cblc = words(&[3, 0, 0, 1, 0, 56, 0, 24, 0, 1, 0, 0]);
    cblc.extend([0; 24]);
    cblc.extend(words(&[1, 1]));
    cblc.extend([20, 20, 32, 1]);
    cblc.extend(words(&[1, 1, 0, 8, 1, 17, 0, 4, 0, 0, 0, 9 + len]));
    let mut cbdt = words(&[3, 0]);
    let [height, width] = [png[23], png[19]];
    cbdt.extend([height, width, at[0] as u8, (at[1] + height as i8) as u8, 20]);
    cbdt.extend((len as u32).to_be_bytes());
    cbdt.extend(png);
    sfnt(&base(vec![(b"CBDT", cbdt), (b"CBLC", cblc)]))
}

#[test]
fn pictures() {
    // Red over blue, 20 by 10, two pixels right of the origin and four below it.
    let half = |c: [u8; 4]| [c; 100].concat();
    let png = encode_png(20, 10, 4, &[half([255, 0, 0, 255]), half([0, 0, 255, 128])].concat());
    for table in ["sbix", "CBDT"] {
        let data = picture_font(table, &png, [2, -4]);
        let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
        assert!(font.has_color(), "{table}");
        assert!(matches!(font.color_art(0, 0, [0; 4]), Err(ColorError::Unsupported(_))));
        let art = font.color_art(1, 0, [0; 4]).unwrap();
        // At its own size, its own pixels.
        let i = art.render(20.0, 0.0).unwrap();
        assert_eq!((i.x, i.y, i.width, i.height), (2, -6, 20, 10), "{table}");
        assert_eq!(pixel(&i, 2, -6), [255, 0, 0, 255]);
        assert_eq!(pixel(&i, 21, -2), [255, 0, 0, 255]);
        assert_eq!(pixel(&i, 21, 3), [0, 0, 128, 128]);
        // Half and twice as large.
        let i = art.render(10.0, 0.0).unwrap();
        assert_eq!((i.x, i.y, i.width, i.height), (1, -3, 10, 5));
        close(pixel(&i, 5, -2), [255, 0, 0, 255]);
        let i = art.render(40.0, 0.0).unwrap();
        assert_eq!((i.x, i.y, i.width, i.height), (4, -12, 40, 20));
        close(pixel(&i, 20, -8), [255, 0, 0, 255]);
        close(pixel(&i, 20, 5), [0, 0, 128, 128]);
        // Leaning a pixel right for each up.
        let i = art.render(20.0, 1.0).unwrap();
        assert_eq!(pixel(&i, 3, -6), [0; 4]);
        close(pixel(&i, 12, -6), [255, 0, 0, 255]);
    }
    // A damaged picture draws nothing.
    let data = picture_font("sbix", &png[..40], [0, 0]);
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    assert!(font.color_art(1, 0, [0; 4]).unwrap().render(20.0, 0.0).is_none());
}

#[test]
fn pictures_in_apples_format() {
    // Red over blue, 20 by 10. Each color is its middle, red less blue, and green less the middle
    // of those; each number is doubled, with 1 for a minus, and its whole 128s come at the end.
    let colors = [[64, 255, -127], [64, -254, -127]];
    let alpha = [255u8, 128].map(|a| [a; 100]).concat();
    let numbers: Vec<i32> = colors.iter().flat_map(|c| c.repeat(100)).collect();
    let small = numbers.iter().map(|n| (n.abs() % 128 * 2 + i32::from(*n < 0)) as u8);
    // The second of every three numbers is one 128 more: skip one, then two at a time.
    let large = (0..200).map(|i| if i == 0 { 1 << 2 | 1 } else { 2 << 2 | 1 });
    let raw: Vec<u8> = alpha.into_iter().chain([0; 10]).chain(small).chain(large).collect();
    let mut picture = b"emj1\0\0\x01\xA1\x14\0\x0A\0\xC8\0\0\0bvx-".to_vec();
    picture.extend((raw.len() as u32).to_le_bytes());
    picture.extend(raw);
    picture.extend(b"bvx$");

    let data = picture_font("sbix", &picture, [2, -4]);
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    let i = font.color_art(1, 0, [0; 4]).unwrap().render(20.0, 0.0).unwrap();
    assert_eq!((i.x, i.y, i.width, i.height), (2, -6, 20, 10));
    assert_eq!(pixel(&i, 2, -6), [255, 0, 0, 255]);
    assert_eq!(pixel(&i, 21, -2), [255, 0, 0, 255]);
    close(pixel(&i, 21, 3), [0, 0, 127, 128]);
    // A damaged one is no artwork: the outline stands in.
    let data = picture_font("sbix", &picture[..300], [0, 0]);
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    assert!(matches!(font.color_art(1, 0, [0; 4]), Err(ColorError::Unsupported(_))));
}

/// A font of 100 units an em whose glyph 1 is this SVG document.
fn svg_font(document: &[u8]) -> Vec<u8> {
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&100u16.to_be_bytes());
    // One document, for glyphs 1 to 1, 14 bytes after its list starts.
    let mut svg = words(&[0, 0, 10, 0, 0, 1, 1, 1, 0, 14, 0, document.len() as i32]);
    svg.extend(document);
    // One palette of one color: blue, green, red, alpha.
    let mut palette = words(&[0, 1, 1, 1, 0, 14, 0]);
    palette.extend([255, 0, 0, 255]);
    sfnt(&[
        (b"CPAL", palette),
        (b"SVG ", svg),
        (b"head", head),
        (b"hhea", vec![0; 36]),
        (b"maxp", vec![0, 0, 0x50, 0, 0, 2]),
    ])
}

/// Glyph 1 with these elements in it, over the whole em with y from the top, 10 pixels a side.
fn svg(inside: &str) -> Option<ColorImage> {
    let document = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1" transform="translate(0 -100)">{inside}</g>
        <g id="glyph2"><path d="M0 0H100V-100H0Z" fill="lime"/></g></svg>"#
    );
    let data = svg_font(document.as_bytes());
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    assert!(font.has_color());
    font.color_art(1, 0, [0, 255, 0, 255]).ok()?.render(10.0, 0.0)
}

#[test]
fn svg_glyphs() {
    // Each draws red on the left and blue on the right, or half of either.
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    let both = r##"<path d="M0 0H50V100H0Z" fill="red"/><path d="M50 0H100V100H50Z" fill="#00f"/>"##;
    let cases = [
        (both.to_string(), red, blue),
        ("<rect width='50' height='100%' fill='rgb(255,0,0)'/><rect x='50%' width='50' height='100' fill='var(--color0, red)'/>".into(), red, blue),
        // A stroke, by a style sheet, with a dash as long as the space.
        ("<style>/* a */ .s{stroke:red;stroke-width:100px} #b{stroke:blue}</style>\
          <g fill='none'><path class='s' d='M0 50h50'/><path class='s' id='b' stroke='lime' stroke-dasharray='50 1000' d='M50 50h200'/></g>".into(), red, blue),
        // Used from elsewhere, moved and larger.
        ("<defs><rect id='r' width='5' height='10'/></defs><g transform='scale(10)'><use href='#r' fill='red'/><use xlink:href='#r' x='5' fill='blue'/></g>".into(), red, blue),
        // Two coats fade as one.
        (format!("<g opacity='.5'><rect width='100' height='100'/>{both}</g>"), [128, 0, 0, 128], [0, 0, 128, 128]),
        // Cut to the left half, by a shape and by how light a mask is.
        (format!("<clipPath id='c'><rect width='50' height='100'/></clipPath><g clip-path='url(#c)'>{both}</g>"), red, [0; 4]),
        (format!("<mask id='m'><rect width='100' height='100' fill='white'/><rect x='50' width='50' height='100'/></mask><g mask='url(#m)'>{both}</g>"), red, [0; 4]),
        // The text's color.
        ("<path d='M0 0H50V100H0Z' fill='red'/><path d='M50 0H100V100H50Z' fill='currentColor'/>".into(), red, [0, 255, 0, 255]),
        // Two colors with nothing between them.
        ("<linearGradient id='g'><stop offset='.5' stop-color='red'/><stop offset='.5' stop-color='blue'/></linearGradient>\
          <rect width='100' height='100' fill='url(#g)'/>".into(), red, blue),
    ];
    for (inside, left, right) in cases {
        let i = svg(&inside).expect(&inside);
        for y in [-10, -5, -1] {
            assert_eq!((pixel(&i, 1, y), pixel(&i, 8, y)), (left, right), "{inside}");
        }
    }
    // A circle's middle and corner, from a radial gradient.
    let i = svg(
        "<radialGradient id='g'><stop stop-color='red'/><stop offset='1' stop-color='blue'/></radialGradient>\
        <circle cx='50' cy='50' r='50' fill='url(#g)'/>",
    )
    .unwrap();
    assert_eq!(pixel(&i, 0, -10)[3] / 128, 0);
    close(pixel(&i, 0, -5), [23, 0, 222, 245]);
    // Ten to the thirtieth copies, to draw or to measure for a clip path.
    let copies: Vec<String> = (0..30)
        .map(|i| format!("<g id='a{}'>{}</g>", i + 1, format!("<use href='#a{i}'/>").repeat(10)))
        .collect();
    let copies = format!("<defs><path id='a0' d='M0 0H9V9Z'/>{}</defs>", copies.concat());
    assert!(svg(&format!("{copies}<use href='#a30'/>")).is_none());
    let clip = "<clipPath id='c' clipPathUnits='objectBoundingBox'><rect width='1' height='1'/></clipPath>";
    assert!(svg(&format!("{copies}{clip}<use href='#a30' clip-path='url(#c)'/>")).is_none());
    // What draws nothing is no artwork, nor is what uses itself.
    for nothing in [
        "",
        "<g id='a'><use href='#a'/></g>",
        "<text>A</text>",
        "<path d='M0 0H50V50Z' fill='none'/>",
    ] {
        assert!(svg(nothing).is_none(), "{nothing}");
    }
}

#[test]
fn svg_glyphs_that_are_packed_or_pictures() {
    // Packed without making it smaller: one stored block, after a file name.
    let text = b"<svg id='glyph1'><path d='M0 0H100V-100H0Z' fill='red'/></svg>";
    let mut packed = b"\x1f\x8b\x08\x08\0\0\0\0\0\0a.svg\0\x01".to_vec();
    packed.extend((text.len() as u16).to_le_bytes());
    packed.extend((!(text.len() as u16)).to_le_bytes());
    packed.extend(text);
    packed.extend([0; 4]);
    packed.extend((text.len() as u32).to_le_bytes());
    // A picture over the whole em.
    let png = encode_png(10, 10, 4, &[255, 0, 0, 255].repeat(100));
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let base64: String = png
        .chunks(3)
        .flat_map(|c| {
            let v = c.iter().chain(&[0, 0]).take(3).fold(0, |v, &b| v << 8 | usize::from(b));
            (0..4).map(move |i| {
                if i > c.len() {
                    '='
                } else {
                    digits[v >> (18 - 6 * i) & 63] as char
                }
            })
        })
        .collect();
    let picture = format!(
        "<svg id='glyph1'><image y='-100' width='100' height='100' href='data:image/png;base64,{base64}'/></svg>"
    );
    for document in [&packed[..], picture.as_bytes()] {
        let data = svg_font(document);
        let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
        let i = font.color_art(1, 0, [0; 4]).unwrap().render(10.0, 0.0).unwrap();
        assert_eq!((i.x, i.y, i.width, i.height), (0, -10, 10, 10));
        assert!(i.rgba.chunks(4).all(|c| c == [255, 0, 0, 255]));
    }
}

#[test]
fn glyphs_in_colors_that_are_not_the_font_s() {
    const GREEN: [u8; 4] = [0, 128, 0, 255];
    // By number in an SVG document.
    let data = svg_font(b"<svg id='glyph1'><path d='M0 0H100V-100H0Z' fill='var(--color0, lime)'/></svg>");
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    assert_eq!(font.palette_count(), 1);
    let own = font.palette(0).unwrap();
    assert_eq!(own.colors().collect::<Vec<_>>(), [[0, 0, 255, 255]]);
    assert_eq!(font.palette(1), None);
    assert_eq!(font.palette_use(0), PaletteUse::default());
    let draw = |p: &FontPalette| {
        let image = font.color_art_in(1, p, [0; 4]).unwrap().render(10.0, 0.0).unwrap();
        pixel(&image, 5, -5)
    };
    assert_eq!(draw(&own), [0, 0, 255, 255]);
    assert_eq!(draw(&FontPalette::new(&[GREEN])), GREEN);

    // And in COLR shapes, gradients included.
    let data = include_bytes!("assets/Noto-COLRv1-Subset.ttf");
    let font = Font::from_bytes(data, 0, FontScaling::EmNormalized).unwrap();
    let fire = font.glyph_index('\u{1f525}').unwrap();
    let own = font.palette(0).unwrap();
    let drawn = font.color_art(fire, 0, [0; 4]).unwrap().render(20.0, 0.0).unwrap();
    let same = font
        .color_art_in(fire, &own, [0; 4])
        .unwrap()
        .render(20.0, 0.0)
        .unwrap();
    assert_eq!(drawn, same);
    let all = FontPalette::new(&vec![GREEN; own.colors().len()]);
    let green = font
        .color_art_in(fire, &all, [0; 4])
        .unwrap()
        .render(20.0, 0.0)
        .unwrap();
    let full = green.rgba.chunks(4).filter(|c| c[3] == 255);
    assert!(full.clone().count() > 50);
    assert!(full.into_iter().all(|c| c == GREEN));
}

#[test]
fn palettes_say_which_background_they_are_for() {
    // Version 1: three palettes of one color, then where each one's flags are.
    let mut palettes = words(&[1, 1, 3, 3, 0, 30, 0, 1, 2, 0, 42, 0, 0, 0, 0]);
    palettes.extend([[0, 0, 1, 255], [0, 0, 2, 255], [0, 0, 3, 255]].concat());
    palettes.extend(words(&[0, 0, 0, 2, 0, 1]));
    let data = sfnt(&[
        (b"CPAL", palettes),
        (b"head", {
            let mut head = vec![0; 54];
            head[18..20].copy_from_slice(&100u16.to_be_bytes());
            head
        }),
        (b"hhea", vec![0; 36]),
        (b"maxp", vec![0, 0, 0x50, 0, 0, 2]),
    ]);
    let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
    assert_eq!(font.palette_count(), 3);
    let uses = [0, 1, 2, 3].map(|i| font.palette_use(i)).map(|u| (u.light, u.dark));
    assert_eq!(uses, [(false, false), (false, true), (true, false), (false, false)]);
    assert_eq!(font.palette(2).unwrap().colors().next(), Some([3, 0, 0, 255]));
}

#[test]
fn a_scaled_font_draws_its_artwork_as_big() {
    let png = encode_png(20, 10, 4, &[255, 0, 0, 255].repeat(200));
    let drawing = b"<svg id='glyph1'><path d='M10 0H60V-80H10Z' fill='red'/></svg>";
    let noto = include_bytes!("assets/Noto-COLRv1-Subset.ttf").to_vec();
    let fire = Font::from_bytes(&noto, 0, FontScaling::EmNormalized)
        .unwrap()
        .glyph_index('\u{1f525}')
        .unwrap();
    let fonts = [
        (picture_font("sbix", &png, [2, -4]), 1),
        (picture_font("CBDT", &png, [2, -4]), 1),
        (svg_font(drawing), 1),
        (noto, fire),
    ];
    for (data, glyph) in fonts {
        let art = |by: f64| {
            let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
            font.scaled(by).color_art(glyph, 0, [0; 4]).unwrap()
        };
        let (own, twice) = (art(1.0).render(40.0, 0.0).unwrap(), art(2.0).render(20.0, 0.0).unwrap());
        assert_eq!(
            (own.x, own.y, own.width, own.height),
            (twice.x, twice.y, twice.width, twice.height)
        );
        assert!(own.rgba.iter().zip(&twice.rgba).all(|(a, b)| a.abs_diff(*b) <= 1));
    }
}

/// A font whose glyph 1 is a square, and in color `deep` lists of paints in each other, each naming the next `copies`
/// times, with a black square in the last.
fn painted(deep: i32, copies: i32) -> Vec<u8> {
    let mut glyf = words(&[1, 0, 0, 100, 100, 3, 0]);
    glyf.extend([1; 4]);
    glyf.extend(words(&[0, 100, 0, -100, 0, 0, 100, 0]));
    let loca = words(&[0, 0, glyf.len() as i32 / 2]);
    // The list of glyphs at 34 has one, whose paint is after its record; the list of layers follows.
    let mut colr = words(&[1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 50, 0, 0, 0, 0, 0, 0]);
    let layers = deep * copies;
    colr.extend(words(&[0, 1, 1, 0, 10]));
    // Six bytes a list of paints: how many, and the first.
    let list = |i: i32| [vec![1, copies as u8], words(&[0, i * copies])].concat();
    colr.extend(list(0));
    let after = 4 + 4 * layers;
    colr.extend(words(&[0, layers]));
    for i in 0..deep {
        for _ in 0..copies {
            colr.extend(words(&[0, after + 6 * i]));
        }
    }
    for i in 1..deep {
        colr.extend(list(i));
    }
    // The square's outline, 6 bytes on to its color.
    colr.extend([10, 0, 0, 6, 0, 1, 2, 0, 0, 0x40, 0]);
    let mut cpal = words(&[0, 1, 1, 1, 0, 14, 0]);
    cpal.extend([0, 0, 0, 255]);
    let mut head = vec![0; 54];
    head[18..20].copy_from_slice(&100u16.to_be_bytes());
    sfnt(&[
        (b"COLR", colr),
        (b"CPAL", cpal),
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", [words(&[1, 0, 80, -20]), vec![0; 28]].concat()),
        (b"loca", loca),
        (b"maxp", vec![0, 0, 0x50, 0, 0, 2]),
    ])
}

#[test]
fn glyphs_of_too_many_paints_are_errors() {
    let art = |deep, copies| {
        let data = painted(deep, copies);
        let font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
        let glyph = font.color_glyph_by_index(1, 0, [0, 0, 0, 255]).map(|g| g.layers.len());
        (font.color_art(1, 0, [0, 0, 0, 255]).map(|_| ()), glyph)
    };
    assert_eq!(art(1, 1), (Ok(()), Ok(1)));
    assert_eq!(art(5, 3), (Ok(()), Ok(243)));
    // 2 to the 40th squares, which nobody could wait for.
    let error = ColorError::Invalid("too many paints");
    assert_eq!(art(40, 2), (Err(error.clone()), Err(error)));
}
