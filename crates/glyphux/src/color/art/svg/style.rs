//! What an element looks like: its attributes, the document's style sheet, and what it inherits.

use super::names::NAMES;
use crate::io::svg::{Element, Lexer, attr};
use crate::shape::FillRule;
use crate::sort::Sort as _;

/// What fills a shape or its outline.
#[derive(Clone, Debug, PartialEq)]
pub enum Ink {
    None,
    /// sRGB with straight alpha.
    Color([f32; 4]),
    /// The text's own color.
    Text,
    /// The gradient of this id, or else a color.
    Gradient(String, [f32; 4]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
}

/// The properties elements inherit.
#[derive(Clone, Debug)]
pub struct Style {
    pub fill: Ink,
    pub fill_opacity: f32,
    pub rule: FillRule,
    pub clip_rule: FillRule,
    pub stroke: Ink,
    pub stroke_opacity: f32,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter: f64,
    pub dashes: Vec<f64>,
    pub dash_offset: f64,
    /// `color`, for `currentColor`: the text's until something sets it.
    pub color: Ink,
    pub visible: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            fill: Ink::Color([0.0, 0.0, 0.0, 1.0]),
            fill_opacity: 1.0,
            rule: FillRule::NonZero,
            clip_rule: FillRule::NonZero,
            stroke: Ink::None,
            stroke_opacity: 1.0,
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter: 4.0,
            dashes: Vec::new(),
            dash_offset: 0.0,
            color: Ink::Text,
            visible: true,
        }
    }
}

/// `size` is what percentages are of.
pub fn number(s: &str, size: f64) -> Option<f64> {
    let s = s.trim();
    let mut lexer = Lexer::new(s);
    let v = lexer.number()?;
    Some(if s.ends_with('%') { v / 100.0 * size } else { v })
}

fn numbers(s: &str) -> Vec<f64> {
    let mut lexer = Lexer::new(s);
    std::iter::from_fn(|| lexer.number()).collect()
}

/// An opacity, from 0 to 1.
pub fn opacity(s: &str) -> Option<f32> {
    number(s, 1.0).map(|v| v.clamp(0.0, 1.0) as f32)
}

/// The id in `url(#id)`, and what follows it.
pub fn url(s: &str) -> Option<(&str, &str)> {
    let (id, rest) = s.trim().strip_prefix("url(")?.split_once(')')?;
    let id = id.trim().trim_matches(['"', '\'']);
    Some((id.strip_prefix('#')?, rest))
}

/// A font's or a document's colors by number, for `var(--color0)`.
pub struct Palette<'a> {
    pub colors: Vec<[f32; 4]>,
    pub sheet: &'a Sheet<'a>,
}

impl Palette<'_> {
    pub fn ink(&self, s: &str, current: &Ink) -> Option<Ink> {
        self.read(s, current, 0)
    }

    /// `depth` is how many variables led here.
    fn read(&self, s: &str, current: &Ink, depth: u8) -> Option<Ink> {
        let s = s.trim();
        if let Some(inner) = s.strip_prefix("var(").and_then(|s| s.strip_suffix(')')) {
            let (name, other) = inner.split_once(',').unwrap_or((inner, ""));
            let name = name.trim();
            let own = name.strip_prefix("--color").and_then(|n| n.parse::<usize>().ok());
            if let Some(c) = own.and_then(|i| self.colors.get(i)) {
                return Some(Ink::Color(*c));
            }
            if depth > 4 {
                return None;
            }
            let set = self.sheet.variable(name);
            return [set, Some(other)]
                .into_iter()
                .flatten()
                .find_map(|s| self.read(s, current, depth + 1));
        }
        if let Some((id, rest)) = url(s) {
            let other = match self.read(rest, current, depth + 1) {
                Some(Ink::Color(c)) => c,
                _ => [0.0; 4],
            };
            return Some(Ink::Gradient(id.to_string(), other));
        }
        Some(match s {
            "none" => Ink::None,
            "currentColor" | "currentcolor" => current.clone(),
            "context-fill" | "context-stroke" => Ink::Text,
            _ => Ink::Color(color(s)?),
        })
    }
}

fn color(s: &str) -> Option<[f32; 4]> {
    let bytes = |v: u32| [v >> 24, v >> 16, v >> 8, v].map(|c| (c & 255) as f32 / 255.0);
    if let Some(hex) = s.strip_prefix('#') {
        let v = u32::from_str_radix(hex, 16).ok()?;
        // One digit stands for two of it.
        let wide = |v: u32| (0..4).fold(0, |w, i| w | (((v >> (4 * i)) & 15) * 17) << (8 * i));
        return Some(bytes(match hex.len() {
            3 => wide(v << 4 | 15),
            4 => wide(v),
            6 => v << 8 | 255,
            8 => v,
            _ => return None,
        }));
    }
    let lower = s.to_ascii_lowercase();
    if let Some((kind, args)) = lower.split_once('(') {
        let args: Vec<&str> = args
            .trim_end_matches(')')
            .split([',', '/', ' '])
            .filter(|s| !s.is_empty())
            .collect();
        let part = |i: usize, size: f64| args.get(i).and_then(|s| number(s, size));
        let alpha = part(3, 1.0).unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        let [r, g, b] = match kind {
            "rgb" | "rgba" => [part(0, 255.0)?, part(1, 255.0)?, part(2, 255.0)?].map(|v| v / 255.0),
            "hsl" | "hsla" => {
                let (h, s, l) = (part(0, 360.0)? / 30.0, part(1, 1.0)?, part(2, 1.0)?);
                [0.0, 8.0, 4.0].map(|n| {
                    let k = (n + h).rem_euclid(12.0);
                    l - s * l.min(1.0 - l) * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
                })
            }
            _ => return None,
        };
        let [r, g, b] = [r, g, b].map(|v| v.clamp(0.0, 1.0) as f32);
        return Some([r, g, b, alpha]);
    }
    if lower == "transparent" {
        return Some([0.0; 4]);
    }
    let i = NAMES.binary_search_by(|(name, _)| (*name).cmp(&lower)).ok()?;
    Some(bytes(NAMES[i].1 << 8 | 255))
}

/// A style sheet's rules, the ones that win last.
pub struct Sheet<'a>(Vec<Rule<'a>>);

struct Rule<'a> {
    selector: Selector<'a>,
    declarations: &'a str,
}

/// One element's name, id and classes; anything else a selector may ask for is not supported.
#[derive(Default)]
struct Selector<'a> {
    name: Option<&'a str>,
    id: Option<&'a str>,
    classes: Vec<&'a str>,
}

impl<'a> Selector<'a> {
    fn parse(s: &'a str) -> Option<Self> {
        let s = s.trim();
        let plain = |c: char| c.is_alphanumeric() || "-_.#*".contains(c);
        if s.is_empty() || !s.chars().all(plain) {
            return None;
        }
        let mut out = Selector::default();
        let mut rest = s;
        while !rest.is_empty() {
            let end = rest[1..].find(['.', '#']).map_or(rest.len(), |i| i + 1);
            let (part, after) = rest.split_at_checked(end)?;
            rest = after;
            if let Some(class) = part.strip_prefix('.') {
                out.classes.push(class);
            } else if let Some(id) = part.strip_prefix('#') {
                out.id = Some(id);
            } else if part != "*" {
                out.name = Some(part);
            }
        }
        Some(out)
    }

    fn weight(&self) -> (bool, usize, bool) {
        (self.id.is_some(), self.classes.len(), self.name.is_some())
    }

    fn fits(&self, e: &Element<'_>) -> bool {
        let has = |class: &str| attr(e, "class").is_some_and(|all| all.split_ascii_whitespace().any(|c| c == class));
        self.name.is_none_or(|n| n == e.name)
            && self.id.is_none_or(|id| attr(e, "id") == Some(id))
            && self.classes.iter().all(|c| has(c))
    }
}

impl<'a> Sheet<'a> {
    /// From the text of the `style` elements.
    pub fn new(css: &'a str) -> Self {
        let mut out = Vec::new();
        for rule in css.split('}') {
            let Some((selectors, declarations)) = rule.rsplit_once('{') else {
                continue;
            };
            for selector in selectors.split(',').filter_map(Selector::parse) {
                out.push(Rule { selector, declarations });
            }
        }
        out.order_by_key(|r| r.selector.weight());
        Sheet(out)
    }

    fn variable(&self, name: &str) -> Option<&str> {
        self.0.iter().rev().find_map(|r| declared(r.declarations, name))
    }
}

fn declared<'s>(declarations: &'s str, key: &str) -> Option<&'s str> {
    declarations.rsplit(';').find_map(|d| {
        let (k, v) = d.split_once(':')?;
        (k.trim() == key).then(|| v.trim().trim_end_matches("!important").trim_end())
    })
}

/// An element with the rules that fit it.
pub struct Styled<'a, 's> {
    /// Which element of the document it is.
    pub node: usize,
    pub element: Element<'a>,
    rules: Vec<&'s str>,
}

impl<'a, 's> Styled<'a, 's> {
    pub fn new(node: usize, element: Element<'a>, sheet: &'s Sheet<'_>) -> Self {
        let rules = sheet.0.iter().filter(|r| r.selector.fits(&element));
        let rules = rules.map(|r| r.declarations).collect();
        Styled { node, element, rules }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        attr(&self.element, key)
    }

    /// Turns percentages of the space around it, of this `size`, into lengths.
    pub fn measure(&mut self, size: [f64; 2]) {
        for (key, value) in &mut self.element.attrs {
            let size = match *key {
                "x" | "x1" | "x2" | "cx" | "rx" | "width" => size[0],
                "y" | "y1" | "y2" | "cy" | "ry" | "height" => size[1],
                "r" => f64::midpoint(size[0] * size[0], size[1] * size[1]).sqrt(),
                _ => continue,
            };
            if let Some(v) = value.trim_end().ends_with('%').then(|| number(value, size)).flatten() {
                *value = v.to_string().into();
            }
        }
    }

    /// Where `href` points, by id.
    pub fn target(&self) -> Option<&str> {
        self.attr("href")
            .or_else(|| self.attr("xlink:href"))?
            .trim()
            .strip_prefix('#')
    }

    /// A property, by its `style` attribute, else the style sheet, else its own attribute.
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.attr("style")
            .and_then(|s| declared(s, key))
            .or_else(|| self.rules.iter().rev().find_map(|r| declared(r, key)))
            .or_else(|| self.attr(key))
            .map(str::trim)
    }

    /// What it and those inside it look like, inside something with style `from`.
    pub fn style(&self, from: &Style, palette: &Palette<'_>) -> Style {
        let mut out = from.clone();
        // An unknown value leaves the property as it was.
        let set = |to: &mut f64, key| {
            if let Some(v) = self.prop(key).and_then(|s| number(s, 1.0)) {
                *to = v;
            }
        };
        set(&mut out.width, "stroke-width");
        set(&mut out.miter, "stroke-miterlimit");
        set(&mut out.dash_offset, "stroke-dashoffset");
        let set = |to: &mut f32, key| {
            if let Some(v) = self.prop(key).and_then(opacity) {
                *to = v;
            }
        };
        set(&mut out.fill_opacity, "fill-opacity");
        set(&mut out.stroke_opacity, "stroke-opacity");
        if let Some(v) = self.prop("color").and_then(|s| palette.ink(s, &from.color)) {
            out.color = v;
        }
        let set = |to: &mut Ink, key| {
            if let Some(v) = self.prop(key).and_then(|s| palette.ink(s, &out.color)) {
                *to = v;
            }
        };
        set(&mut out.fill, "fill");
        set(&mut out.stroke, "stroke");
        let set = |to: &mut FillRule, key| match self.prop(key) {
            Some("evenodd") => *to = FillRule::EvenOdd,
            Some("nonzero") => *to = FillRule::NonZero,
            _ => {}
        };
        set(&mut out.rule, "fill-rule");
        set(&mut out.clip_rule, "clip-rule");
        match self.prop("stroke-linecap") {
            Some("butt") => out.cap = Cap::Butt,
            Some("round") => out.cap = Cap::Round,
            Some("square") => out.cap = Cap::Square,
            _ => {}
        }
        match self.prop("stroke-linejoin") {
            Some("miter") => out.join = Join::Miter,
            Some("round") => out.join = Join::Round,
            Some("bevel") => out.join = Join::Bevel,
            _ => {}
        }
        if let Some(s) = self.prop("stroke-dasharray") {
            out.dashes = numbers(s);
            if out.dashes.iter().any(|&d| d < 0.0) || out.dashes.iter().sum::<f64>() <= 0.0 {
                out.dashes.clear();
            }
        }
        match self.prop("visibility") {
            Some("visible") => out.visible = true,
            Some("hidden" | "collapse") => out.visible = false,
            _ => {}
        }
        out
    }
}
