//! `Shape::resolve_overlaps`: overlapping contours become the outline of their union.

#[cfg(feature = "font")]
use glyphux::io::font::{Font, FontScaling};
use glyphux::*;

fn shape(desc: &str) -> Shape {
    let mut s = Shape::from_description(desc).unwrap();
    s.normalize();
    s.orient_contours(FillRule::NonZero);
    s
}

fn area(s: &Shape) -> f64 {
    s.contours.iter().map(Contour::signed_area).sum()
}

/// Every contour is closed: each edge starts where the previous one ends.
fn assert_closed(s: &Shape) {
    for c in &s.contours {
        for (i, e) in c.edges.iter().enumerate() {
            let prev = &c.edges[(i + c.edges.len() - 1) % c.edges.len()];
            assert!((prev.segment.end() - e.segment.start()).length() < 1e-9, "open contour");
        }
    }
}

#[test]
fn crossing_squares_become_their_union() {
    let mut s = shape("{ 0,0; 0,2; 2,2; 2,0; # } { 1,1; 1,3; 3,3; 3,1; # }");
    assert!(s.resolve_overlaps(FillRule::NonZero));
    assert_eq!(s.contours.len(), 1);
    assert_closed(&s);
    assert!((area(&s) - 7.0).abs() < 1e-9, "area {}", area(&s));
    for p in [Vec2::new(0.5, 0.5), Vec2::new(1.5, 1.5), Vec2::new(2.5, 2.5)] {
        assert!(s.contains(p, FillRule::NonZero), "{p:?}");
    }
    for p in [Vec2::new(2.5, 0.5), Vec2::new(0.5, 2.5)] {
        assert!(!s.contains(p, FillRule::NonZero), "{p:?}");
    }
}

/// Two parts of a stroke that share the corners where they join, one reaching into the other,
/// as those of many Arabic letters do in a variable font: they cross nowhere, but the edges
/// inside go.
#[test]
fn parts_that_share_corners_become_one() {
    for desc in [
        "{ 2,0; 2,1; 4,1; 4,0; # } { 2,0; 0,0; 0,1; 2,1; 2.5,0.5; # }",
        // Both parts reach into the other.
        "{ 2,0; 1.5,0.5; 2,1; 4,1; 4,0; # } { 2,0; 0,0; 0,1; 2,1; 2.5,0.5; # }",
        // They only meet, along an edge.
        "{ 2,0; 2,1; 4,1; 4,0; # } { 2,0; 0,0; 0,1; 2,1; # }",
        // Curves, which leave the corners the way the other part's edges do.
        "{ 2,0; 2,1; (3,1); 4,1; 4,0; (3,0); # } { 2,0; (1,0); 0,0; 0,1; (1,1); 2,1; 2.5,0.5; # }",
    ] {
        let mut s = shape(desc);
        assert_eq!(s.merge_overlaps(FillRule::NonZero), Overlaps::Merged, "{desc}");
        assert_eq!(s.contours.len(), 1, "{desc}");
        assert_closed(&s);
        assert!((area(&s) - 4.0).abs() < 1e-9, "{desc}: area {}", area(&s));
    }
}

/// Squares that meet at a corner have nothing to merge, and come out oriented.
#[test]
fn contours_that_meet_at_a_corner_stay() {
    let mut s = shape("{ 0,0; 0,1; 1,1; 1,0; # } { 1,1; 1,2; 2,2; 2,1; # }");
    let before = s.clone();
    assert_eq!(s.merge_overlaps(FillRule::NonZero), Overlaps::None);
    assert_eq!(s, before);
    s.contours[1].reverse();
    assert_eq!(s.merge_overlaps(FillRule::NonZero), Overlaps::Merged);
    assert!((area(&s) - 2.0).abs() < 1e-9, "area {}", area(&s));
}

#[test]
fn a_covered_contour_is_dropped() {
    // Both turn the same way: the small square is inside the fill (winding 2).
    let mut s = shape("{ 0,0; 0,4; 4,4; 4,0; # } { 1,1; 1,2; 2,2; 2,1; # }");
    assert!(s.resolve_overlaps(FillRule::NonZero));
    assert_eq!(s.contours.len(), 1);
    assert!((area(&s) - 16.0).abs() < 1e-9);
}

#[test]
fn holes_and_separate_contours_stay() {
    for desc in [
        // A square with a square hole.
        "{ 0,0; 0,4; 4,4; 4,0; # } { 1,1; 2,1; 2,2; 1,2; # }",
        // Two squares apart.
        "{ 0,0; 0,1; 1,1; 1,0; # } { 2,0; 2,1; 3,1; 3,0; # }",
    ] {
        let mut s = shape(desc);
        let before = s.clone();
        assert!(!s.resolve_overlaps(FillRule::NonZero), "{desc}");
        assert_eq!(s, before);
    }
}

#[test]
fn curves_crossing() {
    // A blob of quadratics crossing a square's right side twice.
    let mut s =
        shape("{ 0,0; 0,2; 2,2; 2,0; # } { 1.5,1; (1.5,2); 2.5,2; (3.5,2); 3.5,1; (3.5,0); 2.5,0; (1.5,0); # }");
    let before = area(&s);
    assert!(s.resolve_overlaps(FillRule::NonZero));
    assert_eq!(s.contours.len(), 1);
    assert_closed(&s);
    assert!(area(&s) < before, "the overlap is counted once");
    for p in [Vec2::new(1.0, 1.0), Vec2::new(1.8, 1.0), Vec2::new(3.0, 1.0)] {
        assert!(s.contains(p, FillRule::NonZero), "{p:?}");
    }
}

/// Renders the field at `up`x and counts pixels whose coverage differs from an exact
/// rasterization of `truth` by more than 0.5 (visible artifacts).
fn artifact_pixels(field: &Bitmap<4>, truth: &Shape, t: &Transform, up: u32) -> usize {
    let (w, h) = (field.width(), field.height());
    let px_range = t.range.width() * t.projection.scale.x;
    let img = render_sdf(field, w * up, h * up, px_range, t.zero_value());
    let mut proj = t.projection;
    proj.scale *= up as f64;
    let exact = rasterize(truth, w * up, h * up, &proj, FillRule::NonZero, 4);
    img.data()
        .iter()
        .zip(exact.data())
        .filter(|(a, b)| (*a - *b).abs() > 0.5)
        .count()
}

/// One contour that crosses itself at a shallow angle (the notch of Inter's `M`, in
/// thousandths of an em): the two curves' own points at the crossing differ by more than
/// the snapping distance, so the crossing must be one point for both or the pieces don't
/// link and the shape is left with its overlap.
#[test]
fn a_shallow_self_crossing_links_up() {
    let mut c = Contour::new();
    for e in [
        Edge::line(Vec2::new(87.890625, 0.0), Vec2::new(87.890625, 727.5390600000001)),
        Edge::line(
            Vec2::new(87.890625, 727.5390600000001),
            Vec2::new(219.72655999999998, 727.5390600000001),
        ),
        Edge::line(
            Vec2::new(219.72655999999998, 727.5390600000001),
            Vec2::new(398.92578000000003, 268.55469999999997),
        ),
        Edge::quadratic(
            Vec2::new(398.92578000000003, 268.55469999999997),
            Vec2::new(405.27344, 252.4414),
            Vec2::new(413.33008, 228.27148),
        ),
        Edge::quadratic(
            Vec2::new(413.33008, 228.27148),
            Vec2::new(421.38671999999997, 204.10155999999998),
            Vec2::new(430.41992, 175.78125),
        ),
        Edge::quadratic(
            Vec2::new(430.41992, 175.78125),
            Vec2::new(439.45313000000004, 147.46094000000002),
            Vec2::new(447.7539, 119.384766),
        ),
        Edge::quadratic(
            Vec2::new(447.7539, 119.384766),
            Vec2::new(456.05469999999997, 91.30859400000001),
            Vec2::new(462.40234000000004, 67.38281),
        ),
        Edge::line(
            Vec2::new(462.40234000000004, 67.38281),
            Vec2::new(441.89453000000003, 67.38281),
        ),
        Edge::quadratic(
            Vec2::new(441.89453000000003, 67.38281),
            Vec2::new(448.73046999999997, 89.84375),
            Vec2::new(457.03125, 117.43164),
        ),
        Edge::quadratic(
            Vec2::new(457.03125, 117.43164),
            Vec2::new(465.33203000000003, 145.01953),
            Vec2::new(474.36523000000005, 173.58398),
        ),
        Edge::quadratic(
            Vec2::new(474.36523000000005, 173.58398),
            Vec2::new(483.39844, 202.14844000000002),
            Vec2::new(491.69921999999997, 227.05078),
        ),
        Edge::quadratic(
            Vec2::new(491.69921999999997, 227.05078),
            Vec2::new(500.0, 251.95313000000002),
            Vec2::new(506.34765999999996, 268.55469999999997),
        ),
        Edge::line(
            Vec2::new(506.34765999999996, 268.55469999999997),
            Vec2::new(683.10547, 727.5390600000001),
        ),
        Edge::line(
            Vec2::new(683.10547, 727.5390600000001),
            Vec2::new(815.4297, 727.5390600000001),
        ),
        Edge::line(Vec2::new(815.4297, 727.5390600000001), Vec2::new(815.4297, 0.0)),
        Edge::line(Vec2::new(815.4297, 0.0), Vec2::new(724.1211, 0.0)),
        Edge::line(Vec2::new(724.1211, 0.0), Vec2::new(724.1211, 415.52734000000004)),
        Edge::quadratic(
            Vec2::new(724.1211, 415.52734000000004),
            Vec2::new(724.1211, 437.98828000000003),
            Vec2::new(724.36523, 466.79688000000004),
        ),
        Edge::quadratic(
            Vec2::new(724.36523, 466.79688000000004),
            Vec2::new(724.6093999999999, 495.60546999999997),
            Vec2::new(725.3418, 527.34375),
        ),
        Edge::quadratic(
            Vec2::new(725.3418, 527.34375),
            Vec2::new(726.0742, 559.08203),
            Vec2::new(726.8066399999999, 591.7968999999999),
        ),
        Edge::quadratic(
            Vec2::new(726.8066399999999, 591.7968999999999),
            Vec2::new(727.5390600000001, 624.5117),
            Vec2::new(728.02734, 655.2734399999999),
        ),
        Edge::line(
            Vec2::new(728.02734, 655.2734399999999),
            Vec2::new(735.83984, 655.2734399999999),
        ),
        Edge::quadratic(
            Vec2::new(735.83984, 655.2734399999999),
            Vec2::new(725.5859399999999, 621.58203),
            Vec2::new(714.1113, 586.6699),
        ),
        Edge::quadratic(
            Vec2::new(714.1113, 586.6699),
            Vec2::new(702.6367, 551.7578),
            Vec2::new(691.6504, 519.2871),
        ),
        Edge::quadratic(
            Vec2::new(691.6504, 519.2871),
            Vec2::new(680.6640600000001, 486.8164),
            Vec2::new(670.8984399999999, 459.96094),
        ),
        Edge::quadratic(
            Vec2::new(670.8984399999999, 459.96094),
            Vec2::new(661.1328, 433.10546999999997),
            Vec2::new(654.2968999999999, 415.52734000000004),
        ),
        Edge::line(
            Vec2::new(654.2968999999999, 415.52734000000004),
            Vec2::new(491.69921999999997, 0.0),
        ),
        Edge::line(Vec2::new(491.69921999999997, 0.0), Vec2::new(411.13280000000003, 0.0)),
        Edge::line(
            Vec2::new(411.13280000000003, 0.0),
            Vec2::new(246.09375, 415.52734000000004),
        ),
        Edge::quadratic(
            Vec2::new(246.09375, 415.52734000000004),
            Vec2::new(239.25780999999998, 432.61719999999997),
            Vec2::new(229.98047, 458.74023000000005),
        ),
        Edge::quadratic(
            Vec2::new(229.98047, 458.74023000000005),
            Vec2::new(220.70313, 484.86328000000003),
            Vec2::new(209.7168, 516.8457),
        ),
        Edge::quadratic(
            Vec2::new(209.7168, 516.8457),
            Vec2::new(198.73047, 548.8281000000001),
            Vec2::new(187.01172, 584.2285),
        ),
        Edge::quadratic(
            Vec2::new(187.01172, 584.2285),
            Vec2::new(175.29297, 619.6289),
            Vec2::new(163.08594000000002, 655.2734399999999),
        ),
        Edge::line(
            Vec2::new(163.08594000000002, 655.2734399999999),
            Vec2::new(171.875, 655.2734399999999),
        ),
        Edge::quadratic(
            Vec2::new(171.875, 655.2734399999999),
            Vec2::new(172.85155999999998, 627.9297),
            Vec2::new(173.58398, 596.1914),
        ),
        Edge::quadratic(
            Vec2::new(173.58398, 596.1914),
            Vec2::new(174.31640000000002, 564.4531000000001),
            Vec2::new(174.80469000000002, 531.9824),
        ),
        Edge::quadratic(
            Vec2::new(174.80469000000002, 531.9824),
            Vec2::new(175.29297, 499.51171999999997),
            Vec2::new(175.78125, 469.48242),
        ),
        Edge::quadratic(
            Vec2::new(175.78125, 469.48242),
            Vec2::new(176.26953, 439.45313000000004),
            Vec2::new(176.26953, 415.52734000000004),
        ),
        Edge::line(Vec2::new(176.26953, 415.52734000000004), Vec2::new(176.26953, 0.0)),
        Edge::line(Vec2::new(176.26953, 0.0), Vec2::new(87.890625, 0.0)),
    ] {
        c.add_edge(e);
    }
    let mut s = Shape::new();
    s.add_contour(c);
    s.normalize();
    let original = s.clone();
    assert!(s.resolve_overlaps(FillRule::NonZero));
    assert_closed(&s);
    // Inside the little loop below the crossing, in the notch above it, and in a stroke.
    for p in [Vec2::new(452.0, 80.0), Vec2::new(452.0, 140.0), Vec2::new(130.0, 300.0)] {
        assert_eq!(
            s.contains(p, FillRule::NonZero),
            original.contains(p, FillRule::NonZero),
            "{p:?}"
        );
    }
}

/// A variable font's glyphs, whose strokes overlap (`x`, `k`, `y`...), resolve into closed
/// contours filling the same area, and their fields render without the specks the
/// overlapping contour combiner leaves next to the crossings.
#[cfg(feature = "font")]
#[test]
fn variable_font_glyphs() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/web-demo/assets/InterVariable-Latin.ttf"
    );
    let data = std::fs::read(path).unwrap();
    let (mut resolved_total, mut overlapping_total, mut changed) = (0, 0, 0);
    for wght in [400.0, 800.0] {
        let mut font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
        font.set_variation("wght", wght);
        for c in "xykAKMWXYZ&#$48".chars() {
            let original = shape_of(&font, c);
            let mut resolved = original.clone();
            if !resolved.resolve_overlaps(FillRule::NonZero) {
                continue;
            }
            changed += 1;
            assert_closed(&resolved);
            resolved.normalize();
            resolved.orient_contours(FillRule::NonZero);
            let t = Transform::autoframe(original.bounds(), 48, 48, 4.0).unwrap();
            for (x, y) in [(0.3, 0.4), (0.5, 0.5), (0.61, 0.27)] {
                let b = original.bounds();
                let p = Vec2::new(b.left + x * b.width(), b.bottom + y * b.height());
                assert_eq!(
                    resolved.contains(p, FillRule::NonZero),
                    original.contains(p, FillRule::NonZero),
                    "{c} at {wght}: {p:?}"
                );
            }
            let field = |s: &Shape| {
                let mut s = s.clone();
                edge_coloring_simple(&mut s, DEFAULT_ANGLE_THRESHOLD, 0);
                let mut out = Bitmap::<4>::new(48, 48);
                // As the atlas generates them: with the scanline sign correction.
                let config = GeneratorConfig::default().with_sign_correction(Some(FillRule::NonZero));
                generate_mtsdf(&mut out, &s, &t, &config);
                out
            };
            let resolved_artifacts = artifact_pixels(&field(&resolved), &original, &t, 8);
            let overlapping_artifacts = artifact_pixels(&field(&original), &original, &t, 8);
            assert!(
                resolved_artifacts <= overlapping_artifacts,
                "{c} at {wght}: {resolved_artifacts} artifacts resolved, {overlapping_artifacts} not"
            );
            resolved_total += resolved_artifacts;
            overlapping_total += overlapping_artifacts;
        }
    }
    assert!(changed > 10, "only {changed} glyphs had overlaps");
    assert!(
        resolved_total * 10 < overlapping_total,
        "{resolved_total} artifact pixels resolved, {overlapping_total} not"
    );
}

/// Every glyph of a variable font at several weights, and of fonts whose strokes overlap
/// (kanji, whose straight strokes are curves with unevenly spaced control points): the overlaps
/// merge (none are given up on), the outline still fills what the glyph did, and nothing is left
/// to merge.
#[cfg(feature = "font")]
#[test]
fn every_glyph_merges() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/web-demo/assets/");
    let mut merged = 0;
    for (file, weights) in [
        ("InterVariable-Latin.ttf", &[100.0, 250.0, 400.0, 555.0, 900.0][..]),
        ("NotoSansJP-Subset.ttf", &[400.0]),
        ("NotoSansKR-Subset.ttf", &[400.0]),
        ("NotoSansSC-Subset.ttf", &[400.0]),
    ] {
        let data = std::fs::read(format!("{dir}{file}")).unwrap();
        for &wght in weights {
            let mut font = Font::from_bytes(&data, 0, FontScaling::EmNormalized).unwrap();
            font.set_variation("wght", wght);
            for g in 0..font.glyph_count() {
                let Ok(glyph) = font.glyph_by_index(g) else { continue };
                let mut original = glyph.shape;
                original.normalize();
                let mut shape = original.clone();
                let what = format!("glyph {g} of {file} at {wght}");
                match shape.merge_overlaps(FillRule::NonZero) {
                    Overlaps::None => assert_eq!(shape, original, "{what}"),
                    Overlaps::Merged => merged += 1,
                    Overlaps::Kept => panic!("{what}: overlaps left"),
                }
                assert_closed(&shape);
                // Oriented: with the fill on the right of every contour, no point winds
                // around more than once.
                let b = original.bounds();
                for y in 0..24 {
                    for x in 0..24 {
                        let at = |i: i32, lo: f64, hi: f64| lo + (hi - lo) * (f64::from(i) + 0.4871) / 24.0;
                        let p = Vec2::new(at(x, b.left, b.right), at(y, b.bottom, b.top));
                        let filled = original.contains(p, FillRule::NonZero);
                        assert_eq!(shape.winding_number(p), i32::from(filled), "{what}: {p:?}");
                    }
                }
                let before = shape.clone();
                shape.normalize();
                shape.merge_overlaps(FillRule::NonZero);
                let change = (area(&shape) - area(&before)).abs();
                assert!(change < 1e-9, "{what}: merging again changed the area by {change}");
            }
        }
    }
    assert!(merged > 200, "only {merged} glyphs had overlaps");
}

/// A stroke's straight side drawn as a curve, its middle control point far off the middle:
/// contours are cut where they really cross, not where an even pace along the line would be.
#[test]
fn an_unevenly_paced_side_is_cut_where_it_crosses() {
    let mut s = shape("{ 1,-1; 1,3; 1.5,3; 1.5,-1; # }");
    let mut c = Contour::new();
    for (a, b, d) in [
        (Vec2::new(0.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, 2.0)),
        (Vec2::new(0.0, 2.0), Vec2::new(0.4, 2.0), Vec2::new(4.0, 2.0)),
        (Vec2::new(4.0, 2.0), Vec2::new(4.0, 1.0), Vec2::new(4.0, 0.0)),
        (Vec2::new(4.0, 0.0), Vec2::new(3.8, 0.0), Vec2::new(0.0, 0.0)),
    ] {
        c.add_edge(Edge::quadratic(a, b, d));
    }
    s.add_contour(c);
    assert_eq!(s.merge_overlaps(FillRule::NonZero), Overlaps::Merged);
    assert_closed(&s);
    assert!((area(&s) - 9.0).abs() < 1e-9, "area {}", area(&s));
    for e in s.contours.iter().flat_map(|c| &c.edges) {
        let (a, b) = (e.segment.start(), e.segment.end());
        assert!(a.x == b.x || a.y == b.y, "{a:?} to {b:?} should be level or upright");
    }
}

#[cfg(feature = "font")]
fn shape_of(font: &Font<'_>, c: char) -> Shape {
    let mut s = font.glyph(c).unwrap().shape;
    s.normalize();
    s.orient_contours(FillRule::NonZero);
    s
}
