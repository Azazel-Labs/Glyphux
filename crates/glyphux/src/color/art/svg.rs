//! Glyphs drawn by an SVG document in the font's `SVG ` table, as the same steps COLR glyphs are.
//!
//! What fonts use of SVG is here: shapes, groups, `use`, strokes and dashes, linear and radial
//! gradients, opacity, clip paths, masks, blend modes, style sheets with plain selectors, and the
//! font's palettes. Patterns, filters, text and pictures among shapes are left out.

use super::{Affine, ArtPaint, ArtStep, ColorArt, ColorLine, ColorPicture, ColorStop, Drawn, Extend};
use crate::io::decode_png;
use crate::io::font::{Font, ttf_parser};
use crate::io::png_decode::inflate;
use crate::io::svg as doc;
use crate::shape::FillRule;
use crate::{Bounds, Contour, Edge, Shape, Vec2};
use std::collections::HashMap;
use style::{Ink, Palette, Sheet, Style, Styled, number, opacity, url};
use ttf_parser::colr::CompositeMode;

mod names;
mod stroke;
mod style;

/// How deep elements may be inside each other, counting those `use` brings in.
const MAX_DEPTH: u32 = 64;
/// How many elements a glyph may draw. `use` can multiply a few into any number.
const MAX_ELEMENTS: u32 = 20_000;

/// The glyph's SVG artwork; `None` if it has none, or none that draws anything.
pub fn art(font: &Font<'_>, id: u16, palette: u16, foreground: [u8; 4]) -> Option<ColorArt> {
    let face = font.face();
    let document = face.glyph_svg_image(ttf_parser::GlyphId(id))?.data;
    let unpacked;
    let text = if document.starts_with(&[0x1F, 0x8B]) {
        unpacked = gunzip(document)?;
        &unpacked[..]
    } else {
        document
    };
    let text = std::str::from_utf8(text).ok()?;
    let css = style_text(text);
    let tree = Tree::parse(text, &css);
    let glyph = tree.find(&format!("glyph{id}"))?;
    let em = f64::from(face.units_per_em());
    let mut artist = Artist {
        tree: &tree,
        colors: Palette {
            colors: palette_colors(face, palette).unwrap_or_default(),
            sheet: &tree.sheet,
        },
        text: foreground.map(|v| f32::from(v) / 255.0),
        only: Some(glyph),
        size: [em; 2],
        drawn: Drawn::default(),
        picture: None,
        uses_text: false,
        mask: false,
        depth: 0,
        elements: 0,
    };
    // Down in the document is up here, from the baseline.
    let scale = font.enlarged() / em;
    let to_em = Affine([scale, 0.0, 0.0, 0.0, -scale, 0.0]);
    artist.element(0, &Style::default(), to_em);
    if artist.elements > MAX_ELEMENTS {
        return None;
    }
    if artist.drawn.bounds.is_some() {
        return Some(ColorArt::Shapes(artist.drawn.shapes(artist.uses_text)));
    }
    artist.picture.map(ColorArt::Picture)
}

fn gunzip(data: &[u8]) -> Option<Vec<u8>> {
    let flags = *data.get(3)?;
    let mut rest = data.get(10..)?;
    if flags & 4 != 0 {
        let (len, after) = rest.split_first_chunk::<2>()?;
        rest = after.get(usize::from(u16::from_le_bytes(*len))..)?;
    }
    // A file name and a comment, each up to a zero.
    for flag in [8, 16] {
        if flags & flag != 0 {
            rest = &rest[rest.iter().position(|&b| b == 0)? + 1..];
        }
    }
    if flags & 2 != 0 {
        rest = rest.get(2..)?;
    }
    let size = u32::from_le_bytes(*data.last_chunk()?) as usize;
    // Deflate packs no more than about 1000 to one.
    if size > data.len() * 1100 {
        return None;
    }
    inflate(rest, size)
}

fn palette_colors(face: &ttf_parser::Face<'_>, palette: u16) -> Option<Vec<[f32; 4]>> {
    let table = face.raw_face().table(ttf_parser::Tag::from_bytes(b"CPAL"))?;
    let short = |at: usize| Some(usize::from(u16::from_be_bytes(*table.get(at..)?.first_chunk()?)));
    let (entries, palettes) = (short(2)?, short(4)?);
    let records = u32::from_be_bytes(*table.get(8..)?.first_chunk()?) as usize;
    if usize::from(palette) >= palettes {
        return None;
    }
    let first = short(12 + 2 * usize::from(palette))?;
    let colors = table.get(records.checked_add(4 * first)?..)?.get(..4 * entries)?;
    let color = |c: &[u8]| [c[2], c[1], c[0], c[3]].map(|v| f32::from(v) / 255.0);
    Some(colors.chunks_exact(4).map(color).collect())
}

/// What the document's `style` elements say, without comments.
fn style_text(text: &str) -> String {
    let mut out = String::new();
    for element in text.split("<style").skip(1) {
        let css = element.split_once('>').map_or("", |(_, css)| css);
        let css = css.split("</style").next().unwrap_or_default();
        let css = css.trim().trim_start_matches("<![CDATA[").trim_end_matches("]]>");
        for (i, part) in css.split("/*").enumerate() {
            let part = if i == 0 {
                Some(part)
            } else {
                part.split_once("*/").map(|p| p.1)
            };
            out += part.unwrap_or_default();
        }
    }
    out
}

struct Node<'a> {
    tag: doc::Tag<'a>,
    /// The first element after those inside this one.
    end: usize,
}

/// An element's id, without reading its other attributes: documents may hold thousands of glyphs.
fn id(attributes: &str) -> Option<&str> {
    attributes.match_indices("id").find_map(|(i, _)| {
        if !attributes[..i].ends_with(|c: char| c.is_ascii_whitespace()) {
            return None;
        }
        let value = attributes[i + 2..].trim_start().strip_prefix('=')?.trim_start();
        let quote = value.chars().next().filter(|c| "\"'".contains(*c))?;
        value[1..].split(quote).next()
    })
}

/// A document's elements in order.
struct Tree<'a> {
    nodes: Vec<Node<'a>>,
    ids: HashMap<&'a str, usize>,
    sheet: Sheet<'a>,
}

impl<'a> Tree<'a> {
    fn parse(text: &'a str, css: &'a str) -> Tree<'a> {
        let mut nodes: Vec<Node<'a>> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut ids = HashMap::new();
        for tag in doc::tags(text) {
            if tag.closing {
                if let Some(at) = open.iter().rposition(|&i| nodes[i].tag.name == tag.name) {
                    for i in open.drain(at..) {
                        nodes[i].end = nodes.len();
                    }
                }
                continue;
            }
            if !tag.self_closing {
                open.push(nodes.len());
            }
            if let Some(id) = id(tag.attributes) {
                ids.entry(id).or_insert(nodes.len());
            }
            let end = nodes.len() + 1;
            nodes.push(Node { tag, end });
        }
        for i in open {
            nodes[i].end = nodes.len();
        }
        Tree {
            nodes,
            ids,
            sheet: Sheet::new(css),
        }
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    fn styled(&self, i: usize) -> Styled<'a, '_> {
        Styled::new(i, self.nodes[i].tag.element(), &self.sheet)
    }

    /// The elements right inside one.
    fn inside(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let end = self.nodes[i].end;
        let some = move |i: usize| (i < end).then_some(i);
        std::iter::successors(some(i + 1), move |&i| some(self.nodes[i].end))
    }
}

struct Artist<'t, 'a> {
    tree: &'t Tree<'a>,
    colors: Palette<'t>,
    text: [f32; 4],
    /// The glyph's own element: of those around it, only it is drawn.
    only: Option<usize>,
    /// How large the space around is, for percentages.
    size: [f64; 2],
    drawn: Drawn,
    /// A picture on its own.
    picture: Option<ColorPicture>,
    uses_text: bool,
    /// Drawing how much a mask lets through, as alpha.
    mask: bool,
    depth: u32,
    elements: u32,
}

fn place(t: doc::Affine) -> Affine {
    Affine([t.a, t.c, t.e, t.b, t.d, t.f])
}

fn moved(x: f64, y: f64) -> Affine {
    Affine([1.0, 0.0, x, 0.0, 1.0, y])
}

fn transform(e: &Styled<'_, '_>, key: &str) -> Affine {
    let t = e.attr(key).and_then(|t| doc::parse_transform(t).ok());
    t.map_or(Affine::IDENTITY, place)
}

/// From a unit square to a box.
fn unit(b: Bounds) -> Affine {
    Affine([b.width(), 0.0, b.left, 0.0, b.height(), b.bottom])
}

impl<'t, 'a> Artist<'t, 'a> {
    /// An element whose measures are no longer percentages.
    fn measured(&self, i: usize) -> Styled<'a, 't> {
        let mut e = self.tree.styled(i);
        e.measure(self.size);
        e
    }

    fn length(&self, e: &Styled<'_, '_>, key: &str) -> f64 {
        let across = usize::from(key.starts_with(['y', 'h']));
        e.attr(key).and_then(|s| number(s, self.size[across])).unwrap_or(0.0)
    }

    /// Goes from an element's `viewBox` to the space it takes up, a `size` across, which clips what is
    /// in it. Returns whether it does.
    fn view(&mut self, e: &Styled<'_, '_>, size: [Option<&str>; 2], clip: bool, to: &mut Affine) -> bool {
        let size = |i: usize| size[i].and_then(|s| number(s, self.size[i])).unwrap_or(self.size[i]);
        let [wide, high] = [size(0), size(1)];
        let clip = clip && !matches!(e.prop("overflow"), Some("visible" | "auto"));
        if clip {
            let corners = [(0.0, 0.0), (wide, 0.0), (wide, high), (0.0, high)];
            let corners = corners.map(|(x, y)| to.apply(Vec2::new(x, y)));
            let mut contour = Contour::new();
            for i in 0..4 {
                contour.add_edge(Edge::line(corners[i], corners[(i + 1) % 4]));
            }
            let mut shape = Shape::new();
            shape.add_contour(contour);
            self.drawn.clip(shape);
        }
        self.size = [wide, high];
        let mut numbers = doc::Lexer::new(e.attr("viewBox").unwrap_or_default());
        let view: Vec<f64> = std::iter::from_fn(|| numbers.number()).collect();
        let &[x, y, w, h] = &view[..] else {
            return clip;
        };
        if w <= 0.0 || h <= 0.0 {
            return clip;
        }
        self.size = [w, h];
        let (mut sx, mut sy) = (wide / w, high / h);
        let align = e.attr("preserveAspectRatio").unwrap_or("xMidYMid");
        if !align.starts_with("none") {
            let s = if align.contains("slice") {
                sx.max(sy)
            } else {
                sx.min(sy)
            };
            (sx, sy) = (s, s);
        }
        let start = |min: &str, max: &str, room: f64| match align {
            a if a.contains(min) => 0.0,
            a if a.contains(max) => room,
            _ => room / 2.0,
        };
        let left = start("xMin", "xMax", wide - w * sx);
        let top = start("YMin", "YMax", high - h * sy);
        *to = to.compose(Affine([sx, 0.0, left - x * sx, 0.0, sy, top - y * sy]));
        clip
    }

    fn element(&mut self, i: usize, from: &Style, to: Affine) {
        self.elements += 1;
        if self.depth >= MAX_DEPTH || self.elements > MAX_ELEMENTS {
            return;
        }
        let tree = self.tree;
        // On the way to the glyph, what else is there does not show.
        let way = self.only.filter(|&g| i < g && g < tree.nodes[i].end);
        if self.only == Some(i) {
            self.only = None;
        }
        let e = self.measured(i);
        let name = e.element.name;
        let shown = matches!(
            name,
            "svg"
                | "g"
                | "a"
                | "switch"
                | "use"
                | "image"
                | "path"
                | "rect"
                | "circle"
                | "ellipse"
                | "line"
                | "polyline"
                | "polygon"
        );
        if !(shown || way.is_some()) || e.prop("display") == Some("none") {
            return;
        }
        let style = e.style(from, &self.colors);
        let mut to = to.compose(transform(&e, "transform"));
        let around = self.size;
        let mut clipped = false;
        if name == "svg" {
            if i > 0 {
                to = to.compose(moved(self.length(&e, "x"), self.length(&e, "y")));
            }
            clipped = self.view(&e, [e.attr("width"), e.attr("height")], i > 0, &mut to);
        }
        self.depth += 1;
        self.within(&e, to, |artist, alpha| {
            if let Some(glyph) = way {
                let next = tree.inside(i).find(|&c| c <= glyph && glyph < tree.nodes[c].end);
                if let Some(next) = next {
                    artist.element(next, &style, to);
                }
                return;
            }
            match name {
                "svg" | "g" | "a" => artist.children(i, &style, to),
                "switch" => {
                    if let Some(first) = tree.inside(i).next() {
                        artist.element(first, &style, to);
                    }
                }
                "use" => artist.reuse(&e, &style, to),
                "image" => artist.image(&e, to),
                _ if style.visible => artist.shape(&e, &style, to, alpha),
                _ => {}
            }
        });
        self.depth -= 1;
        self.size = around;
        if clipped {
            self.drawn.pop_clip();
        }
    }

    fn children(&mut self, i: usize, style: &Style, to: Affine) {
        let tree = self.tree;
        for child in tree.inside(i) {
            self.element(child, style, to);
        }
    }

    fn reuse(&mut self, e: &Styled<'_, '_>, style: &Style, to: Affine) {
        let tree = self.tree;
        let Some(target) = e.target().and_then(|id| tree.find(id)) else {
            return;
        };
        let mut to = to.compose(moved(self.length(e, "x"), self.length(e, "y")));
        if tree.nodes[target].tag.name != "symbol" {
            self.element(target, style, to);
            return;
        }
        let symbol = tree.styled(target);
        let style = symbol.style(style, &self.colors);
        let around = self.size;
        let clipped = self.view(&symbol, [e.attr("width"), e.attr("height")], true, &mut to);
        self.deeper(target, &style, to);
        self.size = around;
        if clipped {
            self.drawn.pop_clip();
        }
    }

    /// Draws what is inside an element that is not itself drawn.
    fn deeper(&mut self, i: usize, style: &Style, to: Affine) {
        self.depth += 1;
        if self.depth < MAX_DEPTH {
            self.children(i, style, to);
        }
        self.depth -= 1;
    }

    /// Draws an element by `draw` through its clip path, mask, opacity and blending. What opacity
    /// `draw` can apply itself, it is given.
    fn within(&mut self, e: &Styled<'_, '_>, to: Affine, draw: impl FnOnce(&mut Self, f32)) {
        let tree = self.tree;
        let find = |key: &str, name: &str| {
            let (id, _) = url(e.prop(key)?)?;
            tree.find(id).filter(|&i| tree.nodes[i].tag.name == name)
        };
        let (clip, mask) = (find("clip-path", "clipPath"), find("mask", "mask"));
        let alpha = e.prop("opacity").and_then(opacity).unwrap_or(1.0);
        let mode = e.prop("mix-blend-mode").map_or(CompositeMode::SourceOver, blend_mode);
        if alpha == 0.0 {
            return;
        }
        // One coat of paint can be thinner itself. More would show through each other.
        let coats = match e.element.name {
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                1 + u32::from(e.prop("fill") != Some("none") && e.prop("stroke").is_some_and(|s| s != "none"))
            }
            _ => 2,
        };
        let thin = coats == 1;
        let group = mask.is_some() || mode != CompositeMode::SourceOver || (alpha < 1.0 && !thin);

        let clips = clip.map_or(0, |i| self.clip_path(i, e, to, 0));
        if group {
            self.drawn.steps.push(ArtStep::PushGroup(mode));
        }
        draw(self, if thin { alpha } else { 1.0 });
        if alpha < 1.0 && !thin {
            let keep = ArtPaint::Solid([0.0, 0.0, 0.0, alpha]);
            self.drawn.steps.push(ArtStep::PushGroup(CompositeMode::DestinationIn));
            self.drawn.steps.push(ArtStep::Fill(keep));
            self.drawn.steps.push(ArtStep::PopGroup);
        }
        if let Some(mask) = mask {
            self.masked(mask, e, to);
        }
        if group {
            self.drawn.steps.push(ArtStep::PopGroup);
        }
        for _ in 0..clips {
            self.drawn.pop_clip();
        }
    }

    /// Keeps of the group so far what a mask lets through.
    fn masked(&mut self, i: usize, e: &Styled<'_, '_>, to: Affine) {
        let mask = self.tree.styled(i);
        let to = match mask.attr("maskContentUnits") {
            Some("objectBoundingBox") => to.compose(unit(self.bounds(e, 0))),
            _ => to,
        };
        let by_light = mask.prop("mask-type") != Some("alpha");
        // The mask neither adds to where the glyph is nor shows the text's color.
        let (bounds, uses_text) = (self.drawn.bounds, self.uses_text);
        let outer = std::mem::replace(&mut self.mask, by_light);
        self.drawn.steps.push(ArtStep::PushGroup(CompositeMode::DestinationIn));
        let style = mask.style(&Style::default(), &self.colors);
        self.deeper(i, &style, to);
        self.drawn.steps.push(ArtStep::PopGroup);
        self.mask = outer;
        self.drawn.bounds = bounds;
        self.uses_text = uses_text;
    }

    /// Clips to a `clipPath`, and to its own. Returns how many clips that took.
    fn clip_path(&mut self, i: usize, e: &Styled<'_, '_>, to: Affine, depth: u32) -> u32 {
        let tree = self.tree;
        let path = tree.styled(i);
        let mut inner = to.compose(transform(&path, "transform"));
        if path.attr("clipPathUnits") == Some("objectBoundingBox") {
            inner = inner.compose(unit(self.bounds(e, 0)));
        }
        let style = path.style(&Style::default(), &self.colors);
        let mut shape = Shape::new();
        for child in tree.inside(i) {
            self.clip_shape(child, &style, inner, &mut shape);
        }
        self.drawn.clip(shape);
        let own = path.prop("clip-path").and_then(url).and_then(|(id, _)| tree.find(id));
        match own.filter(|_| depth < 8) {
            Some(own) => 1 + self.clip_path(own, e, to, depth + 1),
            None => 1,
        }
    }

    /// Adds a shape in a `clipPath`, wound so that shapes over each other add up.
    fn clip_shape(&self, i: usize, from: &Style, to: Affine, out: &mut Shape) {
        let mut e = self.measured(i);
        let mut style = e.style(from, &self.colors);
        let mut to = to.compose(transform(&e, "transform"));
        if e.element.name == "use" {
            let Some(target) = e.target().and_then(|id| self.tree.find(id)) else {
                return;
            };
            to = to.compose(moved(self.length(&e, "x"), self.length(&e, "y")));
            e = self.measured(target);
            style = e.style(&style, &self.colors);
            to = to.compose(transform(&e, "transform"));
        }
        if e.prop("display") == Some("none") || !style.visible {
            return;
        }
        let Some(mut shape) = outline(&e, style.clip_rule, to) else {
            return;
        };
        let area: f64 = shape.contours.iter().map(Contour::signed_area).sum();
        if style.clip_rule == FillRule::NonZero && area < 0.0 {
            shape.contours.iter_mut().for_each(Contour::reverse);
        }
        out.contours.append(&mut shape.contours);
    }

    /// An element's box in its own units, without its stroke: of a group, all the shapes in it.
    fn bounds(&mut self, e: &Styled<'_, '_>, depth: u32) -> Bounds {
        if let Some(shape) = outline(e, FillRule::NonZero, Affine::IDENTITY) {
            return shape.bounds();
        }
        let tree = self.tree;
        let mut out = Bounds::EMPTY;
        let (inside, to): (Vec<usize>, _) = match e.element.name {
            "g" | "a" | "svg" | "symbol" => (tree.inside(e.node).collect(), Affine::IDENTITY),
            "use" => (
                e.target().and_then(|id| tree.find(id)).into_iter().collect(),
                moved(self.length(e, "x"), self.length(e, "y")),
            ),
            _ => return out,
        };
        for child in inside {
            self.elements += 1;
            if depth >= MAX_DEPTH || self.elements > MAX_ELEMENTS {
                break;
            }
            let child = self.measured(child);
            let b = self.bounds(&child, depth + 1);
            if !b.is_empty() {
                let to = to.compose(transform(&child, "transform"));
                for (x, y) in [
                    (b.left, b.bottom),
                    (b.right, b.bottom),
                    (b.left, b.top),
                    (b.right, b.top),
                ] {
                    let p = to.apply(Vec2::new(x, y));
                    out.include(p, p);
                }
            }
        }
        out
    }

    fn shape(&mut self, e: &Styled<'_, '_>, style: &Style, to: Affine, alpha: f32) {
        if style.fill != Ink::None && e.element.name != "line" {
            if let Some(shape) = outline(e, style.rule, to) {
                self.paint(shape, &style.fill, alpha * style.fill_opacity, e, to);
            }
        }
        if style.stroke == Ink::None || style.width <= 0.0 {
            return;
        }
        let path = match e.element.name {
            "line" => {
                let [x1, y1, x2, y2] = ["x1", "y1", "x2", "y2"].map(|key| self.length(e, key));
                format!("M{x1} {y1}L{x2} {y2}")
            }
            "polyline" => format!("M{}", e.attr("points").unwrap_or_default()),
            _ => doc::path_data(&e.element).unwrap_or_default(),
        };
        let Ok(lines) = doc::parse_lines(&path) else {
            return;
        };
        let [a, b, _, c, d, _] = to.0;
        let scale = (a * d - b * c).abs().sqrt();
        if !(scale > 0.0 && scale.is_finite()) {
            return;
        }
        // Good for glyphs of a thousand pixels.
        let mut shape = stroke::outline(&lines, style, 2e-4 / scale);
        for edge in shape.contours.iter_mut().flat_map(|c| &mut c.edges) {
            for p in edge.segment.control_points_mut() {
                *p = to.apply(*p);
            }
        }
        self.paint(shape, &style.stroke, alpha * style.stroke_opacity, e, to);
    }

    fn paint(&mut self, shape: Shape, ink: &Ink, alpha: f32, e: &Styled<'_, '_>, to: Affine) {
        let thin = |c: [f32; 4]| ArtPaint::Solid([c[0], c[1], c[2], c[3] * alpha]);
        let paint = match ink {
            Ink::None => None,
            Ink::Color(c) => Some(thin(*c)),
            Ink::Text => {
                self.uses_text = true;
                Some(thin(self.text))
            }
            Ink::Gradient(id, other) => match self.tree.find(id) {
                Some(i) => self.gradient(i, alpha, e, to),
                None => Some(thin(*other)),
            },
        };
        let Some(paint) = paint.filter(|p| !matches!(p, ArtPaint::Solid([.., 0.0]))) else {
            return;
        };
        if !self.mask {
            self.coat(shape, paint, None);
            return;
        }
        // How much a mask lets through is how light it is: each coat takes away what it covers and
        // adds its own light.
        let light = |c: [f32; 4]| c[3] * (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
        let white = colors(&paint).iter().all(|c| (light(*c) - c[3]).abs() < 1e-3);
        if !white {
            self.coat(shape.clone(), paint.clone(), Some(CompositeMode::DestinationOut));
        }
        let paint = recolored(paint, |c| [1.0, 1.0, 1.0, light(c)]);
        self.coat(shape, paint, (!white).then_some(CompositeMode::Plus));
    }

    fn coat(&mut self, shape: Shape, paint: ArtPaint, mode: Option<CompositeMode>) {
        if let Some(mode) = mode {
            self.drawn.steps.push(ArtStep::PushGroup(mode));
        }
        self.drawn.clip(shape);
        // There is a clip, so this cannot fail.
        let _ = self.drawn.fill(paint);
        self.drawn.pop_clip();
        if mode.is_some() {
            self.drawn.steps.push(ArtStep::PopGroup);
        }
    }

    fn gradient(&mut self, i: usize, alpha: f32, e: &Styled<'_, '_>, to: Affine) -> Option<ArtPaint> {
        let tree = self.tree;
        // What one does not say, the one it points to may.
        let mut chain = vec![tree.styled(i)];
        let mut stops = self.stops(i, alpha);
        while chain.len() < 8 {
            let Some(next) = chain.last()?.target().and_then(|id| tree.find(id)) else {
                break;
            };
            if stops.is_empty() {
                stops = self.stops(next, alpha);
            }
            chain.push(tree.styled(next));
        }
        let said = |key: &str| chain.iter().find_map(|g| g.attr(key));
        let last = stops.last()?.color;
        if stops.len() == 1 {
            return Some(ArtPaint::Solid(last));
        }
        let extend = match said("spreadMethod") {
            Some("repeat") => Extend::Repeat,
            Some("reflect") => Extend::Reflect,
            _ => Extend::Pad,
        };
        if extend != Extend::Pad {
            // The whole line repeats, whatever part of it the stops are on.
            let first = stops[0].color;
            stops.insert(
                0,
                ColorStop {
                    offset: 0.0,
                    color: first,
                },
            );
            stops.push(ColorStop {
                offset: 1.0,
                color: last,
            });
        }
        let line = ColorLine { stops, extend };
        let relative = said("gradientUnits") != Some("userSpaceOnUse");
        let mut space = to;
        if relative {
            let b = self.bounds(e, 0);
            if b.is_empty() || b.width() <= 0.0 || b.height() <= 0.0 {
                return None;
            }
            space = space.compose(unit(b));
        }
        if let Some(t) = said("gradientTransform") {
            space = space.compose(place(doc::parse_transform(t).ok()?));
        }
        let inverse = space.inverse().ok()?;
        let [wide, high] = if relative { [1.0; 2] } else { self.size };
        // Of percentages that are neither across nor down.
        let both = f64::midpoint(wide * wide, high * high).sqrt();
        let value = |key: &str, size: f64, other: f64| said(key).and_then(|s| number(s, size)).unwrap_or(other);
        if tree.nodes[i].tag.name == "linearGradient" {
            let origin = Vec2::new(value("x1", wide, 0.0), value("y1", high, 0.0));
            let along = Vec2::new(value("x2", wide, wide), value("y2", high, 0.0)) - origin;
            if along.is_zero() {
                return Some(ArtPaint::Solid(last));
            }
            return Some(ArtPaint::Linear {
                inverse,
                origin,
                direction: along / along.dot(along),
                line,
            });
        }
        let center = Vec2::new(value("cx", wide, wide / 2.0), value("cy", high, high / 2.0));
        let r = value("r", both, both / 2.0);
        if r <= 0.0 {
            return Some(ArtPaint::Solid(last));
        }
        let mut focus = Vec2::new(value("fx", wide, center.x), value("fy", high, center.y));
        let inner = value("fr", both, 0.0).clamp(0.0, r);
        // The focus stays inside the circle.
        let (away, room) = ((focus - center).length(), (r - inner) * 0.999);
        if away > room {
            focus = center + (focus - center) * (room / away);
        }
        Some(ArtPaint::Radial {
            inverse,
            center: [focus, center],
            radius: [inner, r],
            line,
        })
    }

    fn stops(&mut self, i: usize, alpha: f32) -> Vec<ColorStop> {
        let tree = self.tree;
        let mut out: Vec<ColorStop> = Vec::new();
        for stop in tree.inside(i).filter(|&s| tree.nodes[s].tag.name == "stop") {
            let e = tree.styled(stop);
            let current = e.prop("color").and_then(|s| self.colors.ink(s, &Ink::Text));
            let current = current.unwrap_or(Ink::Text);
            let mut color = match e.prop("stop-color").and_then(|s| self.colors.ink(s, &current)) {
                Some(Ink::Color(c)) => c,
                Some(Ink::Text) => {
                    self.uses_text = true;
                    self.text
                }
                _ => [0.0, 0.0, 0.0, 1.0],
            };
            color[3] *= alpha * e.prop("stop-opacity").and_then(opacity).unwrap_or(1.0);
            // Stops only go forward.
            let least = out.last().map_or(0.0, |s| s.offset);
            let offset = e.attr("offset").and_then(|s| number(s, 1.0)).unwrap_or(0.0);
            let offset = offset.clamp(0.0, 1.0).max(least);
            // SVG mixes colors and alpha apart, and the line mixes them premultiplied. Where both
            // change, steps between keep the two close.
            if let Some(&before) = out.last() {
                if before.color[3] != color[3] && before.color[..3] != color[..3] {
                    for k in 1..16u8 {
                        let t = f32::from(k) / 16.0;
                        out.push(ColorStop {
                            offset: before.offset + (offset - before.offset) * f64::from(t),
                            color: std::array::from_fn(|c| before.color[c] + (color[c] - before.color[c]) * t),
                        });
                    }
                }
            }
            out.push(ColorStop { offset, color });
        }
        out
    }

    /// Keeps a picture, for a glyph that is nothing else.
    fn image(&mut self, e: &Styled<'_, '_>, to: Affine) {
        let href = e.attr("href").or_else(|| e.attr("xlink:href")).unwrap_or_default();
        let png = href
            .split_once(";base64,")
            .filter(|(kind, _)| *kind == "data:image/png")
            .and_then(|(_, data)| base64(data));
        let Some((png, (w, h, _))) = png.and_then(|p| decode_png(&p).map(|d| (p, d))) else {
            return;
        };
        let (w, h) = (f64::from(w), f64::from(h));
        let size = |i: usize, key: &str| e.attr(key).and_then(|s| number(s, self.size[i]));
        let (wide, high) = (size(0, "width").unwrap_or(w), size(1, "height").unwrap_or(h));
        let scale = (wide / w).min(high / h);
        let left = self.length(e, "x") + (wide - w * scale) / 2.0;
        let bottom = self.length(e, "y") + f64::midpoint(high, h * scale);
        // Pictures are upright, and scaled by the same both ways.
        let [a, b, _, c, d, _] = to.0;
        if b.abs() + c.abs() > 1e-9 || a <= 0.0 || (a + d).abs() > 1e-3 * a || scale <= 0.0 {
            return;
        }
        let at = to.apply(Vec2::new(left, bottom));
        self.picture = Some(ColorPicture {
            png,
            ppem: 1.0 / (a * scale),
            origin: [at.x, at.y],
        });
    }
}

/// A shape element's outline, wound so that nonzero fills it by `rule`.
fn outline(e: &Styled<'_, '_>, rule: FillRule, to: Affine) -> Option<Shape> {
    let [xx, xy, x, yx, yy, y] = to.0;
    let to = doc::Affine {
        a: xx,
        b: yx,
        c: xy,
        d: yy,
        e: x,
        f: y,
    };
    let mut shape = doc::parse_path_data_with(&doc::path_data(&e.element)?, to).ok()?;
    if rule == FillRule::EvenOdd {
        shape.orient_contours(rule);
    }
    Some(shape)
}

fn colors(paint: &ArtPaint) -> Vec<[f32; 4]> {
    match paint {
        ArtPaint::Solid(c) => vec![*c],
        ArtPaint::Linear { line, .. } | ArtPaint::Radial { line, .. } | ArtPaint::Sweep { line, .. } => {
            line.stops.iter().map(|s| s.color).collect()
        }
    }
}

fn recolored(mut paint: ArtPaint, f: impl Fn([f32; 4]) -> [f32; 4]) -> ArtPaint {
    match &mut paint {
        ArtPaint::Solid(c) => *c = f(*c),
        ArtPaint::Linear { line, .. } | ArtPaint::Radial { line, .. } | ArtPaint::Sweep { line, .. } => {
            line.stops.iter_mut().for_each(|s| s.color = f(s.color));
        }
    }
    paint
}

fn blend_mode(name: &str) -> CompositeMode {
    use CompositeMode as M;
    match name {
        "multiply" => M::Multiply,
        "screen" => M::Screen,
        "overlay" => M::Overlay,
        "darken" => M::Darken,
        "lighten" => M::Lighten,
        "color-dodge" => M::ColorDodge,
        "color-burn" => M::ColorBurn,
        "hard-light" => M::HardLight,
        "soft-light" => M::SoftLight,
        "difference" => M::Difference,
        "exclusion" => M::Exclusion,
        "hue" => M::Hue,
        "saturation" => M::Saturation,
        "color" => M::Color,
        "luminosity" => M::Luminosity,
        _ => M::SourceOver,
    }
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ if b.is_ascii_whitespace() => continue,
            _ => return None,
        };
        held = held << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    Some(out)
}
