//! How much a CFF glyph comes to: its steps can call lists of others, and those more in turn, however many times. This
//! follows the calls as the parser does, without drawing.

use ttf_parser::{Face, Tag};

/// The most steps that the lists a glyph calls may come to, in bytes: about as many points as a TrueType glyph can have.
const MOST: u32 = 1 << 18;
/// What a call counts as besides its steps, so that empty lists end too.
const CALL: u32 = 16;
/// How deep the parser follows calls.
const DEEPEST: u8 = 10;
/// The most regions the parser blends.
const REGIONS: usize = 64;

/// What glyph `id`'s calls come to: `None` when it's so much that no font means it, or when it can't be told.
pub(super) fn work(face: &Face<'_>, id: u16) -> Option<u32> {
    let table = |tag| face.raw_face().table(Tag::from_bytes(tag));
    let (font, steps) = if face.tables().cff.is_some() {
        Cff::first(table(b"CFF ")?, id)?
    } else if face.tables().cff2.is_some() {
        Cff::second(table(b"CFF2")?, id)?
    } else {
        return Some(0);
    };
    let mut walk = Walk {
        regions: font.store.map_or(Some(0), |store| regions(store, 0)),
        font,
        left: MOST,
        stack: Vec::new(),
        stems: 0,
        width: false,
        accented: false,
    };
    // The parser draws nothing without the first regions.
    if walk.regions.is_none() {
        return Some(0);
    }
    match steps.map(|steps| walk.run(steps, 0)) {
        Some(Err(End::TooMuch)) => None,
        _ => Some(MOST - walk.left),
    }
}

/// Why a walk stops early.
enum End {
    /// The parser stops there: the glyph is done, or broken.
    Over,
    TooMuch,
}

struct Cff<'a> {
    global: Index<'a>,
    local: Option<Index<'a>>,
    glyphs: Index<'a>,
    /// Which names the glyphs have, for accents, in the first format.
    names: Names<'a>,
    /// Where variations are, in the second format.
    store: Option<&'a [u8]>,
    second: bool,
}

enum Names<'a> {
    /// The standard ones, in order.
    Standard,
    None,
    Listed(&'a [u8]),
}

impl<'a> Cff<'a> {
    /// The first format, and glyph `id`'s steps, if it's there.
    fn first(data: &'a [u8], id: u16) -> Option<(Self, Option<&'a [u8]>)> {
        let mut s = Bytes(data.get(usize::from(*data.get(2)?).max(4)..)?);
        Index::read(&mut s, false)?;
        let top = Index::read(&mut s, false)?.get(0)?;
        Index::read(&mut s, false)?;
        let global = Index::read(&mut s, false)?;
        let at = |offset: usize| data.get(offset..).map(Bytes);
        let glyphs = Index::read(&mut at(offset(top, 17)?)?, false)?;
        // Where a list of a glyph's own calls is, from the range of the settings it's in.
        let local = |range: Option<(usize, usize)>| {
            let (len, start) = range?;
            let settings = data.get(start..start.checked_add(len)?)?;
            Index::read(&mut at(start.checked_add(offset(settings, 19)?)?)?, false)
        };
        // Big fonts are in parts, which have their own.
        let local = if numbers(top, 1230, false).is_some() {
            let fonts = Index::read(&mut at(offset(top, 1236)?)?, false)?;
            let select = data.get(offset(top, 1237)?..)?;
            let font = part(select, id, glyphs.count).and_then(|i| fonts.get(u32::from(i)));
            font.and_then(|font| local(pair(font, true)))
        } else {
            local(pair(top, false))
        };
        let names = match offset(top, 15) {
            None | Some(0) => Names::Standard,
            Some(1 | 2) => Names::None,
            Some(at) => Names::Listed(data.get(at..)?),
        };
        let steps = glyphs.get(u32::from(id));
        let font = Self {
            global,
            local,
            glyphs,
            names,
            store: None,
            second: false,
        };
        Some((font, steps))
    }

    /// The second format, and glyph `id`'s steps, if it's there.
    fn second(data: &'a [u8], id: u16) -> Option<(Self, Option<&'a [u8]>)> {
        let len = Bytes(data.get(3..)?).u16()?;
        let mut s = Bytes(data.get(usize::from(*data.get(2)?).max(5)..)?);
        let top = s.take(usize::from(len))?;
        let global = Index::read(&mut s, true)?;
        let at = |offset: usize| data.get(offset..).map(Bytes);
        let glyphs = Index::read(&mut at(offset(top, 17)?)?, true)?;
        // The first list of calls there is, for every glyph.
        let mut local = None;
        if let Some(fonts) = offset(top, 1236) {
            let fonts = Index::read(&mut at(fonts)?, true)?;
            for font in (0..fonts.count).map_while(|i| fonts.get(i)) {
                let Some((len, start)) = pair(font, true) else { continue };
                let settings = data.get(start..start.checked_add(len)?)?;
                let calls = operands(settings, 19, true).and_then(|o| whole(&o));
                if let Some(at_calls) = calls.and_then(|calls| start.checked_add(calls)) {
                    local = Some(Index::read(&mut at(at_calls)?, true)?);
                    break;
                }
            }
        }
        let store = match offset(top, 24) {
            // After its length.
            Some(at) => data.get(at.checked_add(2)?..)?,
            None => &[],
        };
        let steps = glyphs.get(u32::from(id));
        let font = Self {
            global,
            local: Some(local.unwrap_or_default()),
            glyphs,
            names: Names::None,
            store: Some(store),
            second: true,
        };
        Some((font, steps))
    }

    /// The glyph of a character in the standard encoding, which an accented letter names its two by.
    fn standard(&self, code: u8) -> Option<u32> {
        const RANGES: [(u8, u8, u16); 14] = [
            (32, 126, 1),
            (161, 175, 96),
            (177, 180, 111),
            (182, 189, 115),
            (191, 191, 123),
            (193, 200, 124),
            (202, 203, 132),
            (205, 208, 134),
            (225, 225, 138),
            (227, 227, 139),
            (232, 235, 140),
            (241, 241, 144),
            (245, 245, 145),
            (248, 251, 146),
        ];
        let range = RANGES.iter().find(|(first, last, _)| (*first..=*last).contains(&code));
        let name = range.map_or(0, |(first, _, name)| name + u16::from(code - first));
        let list = match self.names {
            Names::Standard => return (code <= 228).then_some(u32::from(name)),
            Names::None => return None,
            Names::Listed(_) if name == 0 => return Some(0),
            Names::Listed(list) => list,
        };
        let mut s = Bytes(list);
        let format = s.u8()?;
        let mut glyph = 1;
        while glyph < self.glyphs.count {
            let first = s.u16()?;
            let more = match format {
                0 => 0,
                1 => u16::from(s.u8()?),
                _ => s.u16()?,
            };
            if first <= name && name - first <= more {
                return Some(glyph + u32::from(name - first));
            }
            glyph += u32::from(more) + 1;
        }
        None
    }
}

struct Walk<'a> {
    font: Cff<'a>,
    left: u32,
    /// The numbers before a step, NaN where one depends on how bold the font is and the like.
    stack: Vec<f32>,
    stems: usize,
    /// Whether the glyph's width was there, which is one more number before its first step.
    width: bool,
    /// Whether the glyph is put together of two others.
    accented: bool,
    /// How many numbers there are to blend with each: `None` when that isn't in the font.
    regions: Option<usize>,
}

impl<'a> Walk<'a> {
    fn spend(&mut self, steps: u32) -> Result<(), End> {
        self.left = self.left.checked_sub(steps).ok_or(End::TooMuch)?;
        Ok(())
    }

    fn run(&mut self, steps: &'a [u8], depth: u8) -> Result<(), End> {
        let second = self.font.second;
        let mut s = Bytes(steps);
        while let Some(step) = s.u8() {
            // The glyph has the steps it has.
            if depth > 0 {
                self.spend(1)?;
            }
            let numbers = self.stack.len();
            match step {
                0 | 2 | 9 | 13 | 17 => return Err(End::Over),
                11 | 14 if second => return Err(End::Over),
                15 | 16 if !second => return Err(End::Over),
                10 | 29 => self.call(step == 29, depth)?,
                11 => return Ok(()),
                12 => {
                    if !matches!(s.u8(), Some(34..=37)) {
                        return Err(End::Over);
                    }
                    self.stack.clear();
                }
                14 => return self.end(depth),
                15 => {
                    let index = self.stack.pop().filter(|_| numbers == 1).ok_or(End::Over)?;
                    let index = u16::try_from(int(index)?).map_err(|_| End::Over)?;
                    let store = self.font.store.unwrap_or_default();
                    self.regions = Some(regions(store, index).ok_or(End::Over)?);
                }
                16 => self.blend()?,
                1 | 3 | 18 | 23 | 19 | 20 => {
                    self.width |= numbers % 2 == 1;
                    self.stems += numbers / 2;
                    self.stack.clear();
                    if matches!(step, 19 | 20) {
                        s.0 = s.0.get(self.stems.div_ceil(8)..).unwrap_or_default();
                    }
                }
                28 => self.push(f32::from(s.u16().ok_or(End::Over)? as i16))?,
                32..=246 => self.push(f32::from(i16::from(step) - 139))?,
                247..=254 => {
                    let low = i16::from(s.u8().ok_or(End::Over)?);
                    let high = |from: u8| i16::from(step - from) * 256 + low + 108;
                    self.push(f32::from(if step < 251 { high(247) } else { -high(251) }))?;
                }
                255 => {
                    let number = s.u32().ok_or(End::Over)? as i32;
                    self.push(number as f32 / 65536.0)?;
                }
                // The rest draw or move with every number there is.
                _ => {
                    self.width |= matches!((step, numbers), (4 | 22, 2) | (21, 3));
                    self.stack.clear();
                }
            }
        }
        Ok(())
    }

    fn push(&mut self, number: f32) -> Result<(), End> {
        if self.stack.len() == if self.font.second { 513 } else { 48 } {
            return Err(End::Over);
        }
        self.stack.push(number);
        Ok(())
    }

    fn call(&mut self, global: bool, depth: u8) -> Result<(), End> {
        let number = self.stack.pop().filter(|_| depth < DEEPEST).ok_or(End::Over)?;
        let list = if global {
            Some(self.font.global)
        } else {
            self.font.local
        };
        let list = list.ok_or(End::Over)?;
        let from = match list.count {
            0..1240 => 107,
            1240..33900 => 1131,
            _ => 32768,
        };
        let index = int(number)?.checked_add(from).and_then(|i| u32::try_from(i).ok());
        let steps = index.and_then(|i| list.get(i)).ok_or(End::Over)?;
        self.spend(CALL)?;
        self.run(steps, depth + 1)
    }

    /// The end of a glyph, which can be an accented letter: two others, one over the other.
    fn end(&mut self, depth: u8) -> Result<(), End> {
        let numbers = self.stack.len();
        if numbers == 4 || (numbers == 5 && !self.width) {
            let (accent, base) = (self.stack[numbers - 1], self.stack[numbers - 2]);
            self.width |= numbers == 5;
            self.stack.clear();
            self.accented = true;
            if depth == DEEPEST {
                return Err(End::Over);
            }
            let mut found = [None; 2];
            for (found, code) in found.iter_mut().zip([base, accent]) {
                // The names are gone through.
                self.spend(CALL + self.font.glyphs.count / 16)?;
                let code = u8::try_from(int(code)?).map_err(|_| End::Over)?;
                let glyph = self.font.standard(code).ok_or(End::Over)?;
                *found = self.font.glyphs.get(glyph);
            }
            for steps in found {
                self.run(steps.ok_or(End::Over)?, depth + 1)?;
            }
        } else if numbers == 1 && !self.width {
            self.width = true;
            self.stack.clear();
        }
        // The parser goes on after the calls around an accented letter's parts.
        if self.accented { Ok(()) } else { Err(End::Over) }
    }

    /// Numbers that depend on how bold the font is and the like.
    fn blend(&mut self) -> Result<(), End> {
        // The parser can't take there being none.
        let count = self.stack.pop().ok_or(End::TooMuch)?;
        let count = usize::from(u16::try_from(int(count)?).map_err(|_| End::Over)?);
        let regions = self.regions.unwrap_or(0);
        let start = self.stack.len().checked_sub(count * (regions + 1)).ok_or(End::Over)?;
        self.stack.truncate(start + count);
        if regions > 0 {
            self.stack[start..].fill(f32::NAN);
        }
        Ok(())
    }
}

/// A whole number, as the parser makes them.
fn int(number: f32) -> Result<i32, End> {
    if number.is_nan() {
        return Err(End::TooMuch);
    }
    let there = number >= i32::MIN as f32 && number < i32::MAX as f32;
    there.then_some(number as i32).ok_or(End::Over)
}

/// How many regions list `index` of a variation store has, if it's there and the parser takes that many.
fn regions(store: &[u8], index: u16) -> Option<usize> {
    let mut s = Bytes(store.get(6..)?);
    let lists = s.take(4 * usize::from(s.clone().u16()?) + 2)?;
    let at = Bytes(lists.get(2 + 4 * usize::from(index)..)?).u32()?;
    let mut s = Bytes(store.get(usize::try_from(at).ok()?.checked_add(4)?..)?);
    let count = usize::from(s.u16()?);
    s.take(2 * count)?;
    (count <= REGIONS).then_some(count)
}

/// Which of a font's parts glyph `id` is in.
fn part(select: &[u8], id: u16, glyphs: u32) -> Option<u8> {
    let mut s = Bytes(select);
    if s.u8()? == 0 {
        return s.0.get(usize::from(id)).filter(|_| u32::from(id) < glyphs).copied();
    }
    let ranges = s.u16()?;
    let mut first = s.u16()?;
    for _ in 0..ranges {
        let (part, next) = (s.u8()?, s.u16()?);
        if (first..next).contains(&id) {
            return Some(part);
        }
        first = next;
    }
    None
}

/// The numbers of `wanted` in settings, the first time it's there or the last.
fn operands(settings: &[u8], wanted: u16, first: bool) -> Option<Vec<f64>> {
    let mut s = Bytes(numbers(settings, wanted, first)?);
    let mut found = Vec::new();
    while let Some(b) = s.u8() {
        found.push(match b {
            28 => f64::from(s.u16()? as i16),
            29 => f64::from(s.u32()? as i32),
            30 => real(&mut s)?,
            247..=250 => f64::from((i32::from(b) - 247) * 256 + i32::from(s.u8()?) + 108),
            251..=254 => f64::from(-(i32::from(b) - 251) * 256 - i32::from(s.u8()?) - 108),
            _ => f64::from(i32::from(b) - 139),
        });
    }
    Some(found)
}

/// The bytes of the numbers before `wanted` in settings, the first time it's there or the last.
fn numbers(settings: &[u8], wanted: u16, first: bool) -> Option<&[u8]> {
    let mut s = Bytes(settings);
    let (mut start, mut found) = (settings, None);
    while let Some(b) = s.u8() {
        let before = start.len() - s.0.len() - 1;
        let name = match b {
            12 => match s.u8() {
                Some(b) => 1200 + u16::from(b),
                None => break,
            },
            0..=27 | 31 | 255 => u16::from(b),
            _ => {
                let skip = match b {
                    28 => 2,
                    29 => 4,
                    30 => {
                        s.0.iter()
                            .position(|b| b >> 4 == 15 || b & 15 == 15)
                            .map_or(s.0.len(), |i| i + 1)
                    }
                    247..=254 => 1,
                    _ => 0,
                };
                s.0 = s.0.get(skip..).unwrap_or_default();
                continue;
            }
        };
        if name == wanted {
            found = Some(&start[..before]);
            if first {
                break;
            }
        }
        start = s.0;
    }
    found
}

/// A number written out in digits, two a byte.
fn real(s: &mut Bytes<'_>) -> Option<f64> {
    let mut text = String::new();
    loop {
        let b = s.u8()?;
        for digit in [b >> 4, b & 15] {
            match digit {
                15 => return text.parse().ok(),
                _ if text.len() >= 64 => return None,
                0..=9 => text.push(char::from(b'0' + digit)),
                10 => text.push('.'),
                11 => text.push('E'),
                12 if text.len() < 63 => text.push_str("E-"),
                14 => text.push('-'),
                _ => return None,
            }
        }
    }
}

/// A setting that is where something is: the last there is.
fn offset(settings: &[u8], wanted: u16) -> Option<usize> {
    whole(&operands(settings, wanted, false)?)
}

fn whole(numbers: &[f64]) -> Option<usize> {
    match numbers {
        [n] => usize::try_from(*n as i32).ok(),
        _ => None,
    }
}

/// How long the settings of a font's part are, and where.
fn pair(settings: &[u8], first: bool) -> Option<(usize, usize)> {
    match operands(settings, 18, first)?[..] {
        [len, at] => Some((usize::try_from(len as i32).ok()?, usize::try_from(at as i32).ok()?)),
        _ => None,
    }
}

/// A list of things of any length.
#[derive(Clone, Copy, Default)]
struct Index<'a> {
    count: u32,
    /// Where each starts, `size` bytes a number, and where the last ends.
    offsets: &'a [u8],
    size: usize,
    data: &'a [u8],
}

impl<'a> Index<'a> {
    /// The list at the start of `s`, whose count is 4 bytes when `wide` and 2 otherwise.
    fn read(s: &mut Bytes<'a>, wide: bool) -> Option<Self> {
        let count = if wide { s.u32()? } else { u32::from(s.u16()?) };
        if count == 0 || count == u32::MAX {
            return Some(Self::default());
        }
        let size = usize::from(s.u8().filter(|size| (1..=4).contains(size))?);
        let mut index = Self {
            count,
            offsets: s.take(usize::try_from(count + 1).ok()?.checked_mul(size)?)?,
            size,
            data: &[],
        };
        let Some(end) = index.offset(count) else {
            return Some(Self::default());
        };
        index.data = s.take(end)?;
        Some(index)
    }

    fn offset(&self, i: u32) -> Option<usize> {
        let at = usize::try_from(i).ok()?.checked_mul(self.size)?;
        let bytes = self.offsets.get(at..at.checked_add(self.size)?)?;
        bytes.iter().fold(0, |n, &b| n << 8 | usize::from(b)).checked_sub(1)
    }

    fn get(&self, i: u32) -> Option<&'a [u8]> {
        if i >= self.count {
            return None;
        }
        self.data.get(self.offset(i)?..self.offset(i + 1)?)
    }
}

/// What is left to read.
#[derive(Clone)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
}
