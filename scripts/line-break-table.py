#!/usr/bin/env python3
"""Writes the line breaker's table (and its test cases) from Unicode's data files.

    python scripts/line-break-table.py <directory>

The directory holds these files of one Unicode version, from https://www.unicode.org/Public/<version>/ucd/ (all in the
directory itself): extracted/DerivedLineBreak.txt, extracted/DerivedEastAsianWidth.txt,
extracted/DerivedGeneralCategory.txt, emoji/emoji-data.txt and auxiliary/LineBreakTest.txt. To move to a newer Unicode, run this and then the tests of
glyphux-gpu: a rule that UAX #14 changed shows up as a test case that fails.
"""

import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent / "crates" / "glyphux-gpu"
TABLE = ROOT / "src" / "paragraph" / "linebreak" / "table.rs"
CASES = ROOT / "tests" / "data" / "line-break-cases.txt"

# The classes the breaker tells apart, in order. Those of UAX #14, but for: AI, SG and XX are AL, SA is CM or AL, and
# PI and PF (opening and closing quotation marks), DC (the dotted circle), EP and AE (pictographs that have no character
# yet) and IT (marks that repeat the letter before them) are split off QU, AL, ID, AL and NS.
CLASSES = """AL HL NU ID EP AE CJ IT H2 H3 JL JV JT AK AS AP VI VF DC EB EM RI SP BK CR LF NL ZW ZWJ CM WJ GL CB B2 BA BB
HY HH IN NS QU PI PF OP CL CP EX SY IS PR PO""".split()
# Set beside the class: the character is East Asian (UAX #11: fullwidth, wide or halfwidth), ...
EAST_ASIAN = 0x40
# ... and, of PR and PO, that it's fullwidth, wide or ambiguous, which CSS's `line-break: loose` asks.
WIDE_AFFIX = 0x80
# The table has three levels, and holds runs that are the same once: a character's low BITS are its place in a block, the
# next GROUP_BITS the block's place in a group of blocks. It reaches up to END: past that there are only ideographs and
# plane 14's marks.
BITS = 4
GROUP_BITS = 3
END = 0x20000


def ranges(path):
    """Each (first, last, value) in a data file, its `@missing` defaults first."""
    missing, given = [], []
    for line in path.read_text(encoding="utf-8").splitlines():
        into = given
        if line.startswith("# @missing:"):
            line, into = line[len("# @missing:") :], missing
        line = line.split("#")[0].strip()
        if not line:
            continue
        span, value = [part.strip() for part in line.split(";")[:2]]
        first, _, last = span.partition("..")
        into.append((int(first, 16), int(last or first, 16), value))
    return missing + given


def values(path, default=""):
    of = [default] * 0x110000
    for first, last, value in ranges(path):
        of[first : last + 1] = [value] * (last + 1 - first)
    return of


def classes(data):
    breaks = values(data / "DerivedLineBreak.txt")
    widths = values(data / "DerivedEastAsianWidth.txt")
    category = values(data / "DerivedGeneralCategory.txt")
    pictographs = set()
    for first, last, value in ranges(data / "emoji-data.txt"):
        if value == "Extended_Pictographic":
            pictographs.update(range(first, last + 1))

    # The files give the defaults of unassigned characters by name.
    names = {"Unknown": "XX", "Ideographic": "ID", "Prefix_Numeric": "PR", "Neutral": "N", "Wide": "W"}
    out = bytearray(0x110000)
    for c in range(0x110000):
        kind = names.get(breaks[c], breaks[c])
        width = names.get(widths[c], widths[c])
        group = category[c]
        if kind in ("AI", "SG", "XX"):
            kind = "AL"
        elif kind == "SA":
            kind = "CM" if group in ("Mn", "Mc") else "AL"
        elif kind == "QU" and group in ("Pi", "Pf"):
            kind = group.upper()
        elif kind == "NS" and group.startswith("L"):
            kind = "IT"
        # LB30b: an emoji modifier stays with a pictograph that has no character yet.
        if c in pictographs and group == "Cn":
            kind = {"ID": "EP", "AL": "AE"}[kind]
        if c == 0x25CC:
            assert kind == "AL"
            kind = "DC"
        out[c] = CLASSES.index(kind)
        if width in ("F", "W", "H"):
            out[c] |= EAST_ASIAN
        if kind in ("PR", "PO") and width in ("F", "W", "A"):
            out[c] |= WIDE_AFFIX
    return out


def literal(name, about, kind, data):
    rows = []
    for at in range(0, len(data), 24):
        rows.append("    " + " ".join(f"{b}," for b in data[at : at + 24]))
    body = "\n".join(rows)
    return f"/// {about}\n#[rustfmt::skip]\npub(super) static {name}: [{kind}; {len(data)}] = [\n{body}\n];\n"


def shared(data, size):
    """The different runs of `size` in `data`, one after another, and which one each place has."""
    runs, places = {}, []
    for at in range(0, len(data), size):
        places.append(runs.setdefault(tuple(data[at : at + size]), len(runs)))
    return [value for run in runs for value in run], places


def write_table(data, version):
    of = classes(data)
    blocks, places = shared(of[:END], 1 << BITS)
    groups, index = shared(places, 1 << GROUP_BITS)
    assert max(index) < 256
    # Past the table: planes 2 and 3 are ideographs, plane 14 has marks, and everything else is unassigned.
    ideograph = CLASSES.index("ID") | EAST_ASIAN
    for c in range(END, 0x110000):
        rest = c & 0xFFFF
        if 2 <= c >> 16 <= 3 and rest <= 0xFFFD:
            want = ideograph
        elif c == 0xE0001 or 0xE0020 <= c <= 0xE007F or 0xE0100 <= c <= 0xE01EF:
            want = CLASSES.index("CM")
        else:
            want = CLASSES.index("AL")
        assert of[c] == want, (hex(c), CLASSES[of[c] & 63], of[c] >> 6)

    names = "\n".join(f"pub(super) const {name}: u8 = {i};" for i, name in enumerate(CLASSES))
    TABLE.parent.mkdir(parents=True, exist_ok=True)
    text = f"""//! The line breaking class of every character of Unicode {version}, written by scripts/line-break-table.py.
//!
//! Made from Unicode's data files, whose license is in this crate's LICENSE-UNICODE.

{names}
/// How many classes there are.
pub(super) const CLASSES: usize = {len(CLASSES)};
/// Set beside the class of an East Asian character (UAX #11: fullwidth, wide or halfwidth).
pub(super) const EAST_ASIAN: u8 = {EAST_ASIAN:#x};
/// Set beside [`PR`] and [`PO`] when the character is fullwidth, wide or ambiguous.
pub(super) const WIDE_AFFIX: u8 = {WIDE_AFFIX:#x};
/// A character's place in its block is this many of its low bits, ...
pub(super) const BITS: u32 = {BITS};
/// ... and the block's in its group this many of the next.
pub(super) const GROUP_BITS: u32 = {GROUP_BITS};

{literal("INDEX", f"The group of each {1 << (BITS + GROUP_BITS)} characters below U+{END:X}.", "u8", index)}
{literal("GROUPS", "The blocks of each group.", "u16", groups)}
{literal("BLOCKS", "The class of each character of each block, and what's set beside it.", "u8", blocks)}"""
    TABLE.write_text(text, encoding="utf-8", newline="\n")
    print(f"{TABLE.name}: {len(index) + 2 * len(groups) + len(blocks)} bytes")


def write_cases(data, version):
    lines = [
        f"# LineBreakTest.txt of Unicode {version}, shortened by scripts/line-break-table.py: characters in hexadecimal, and",
        "# a / where a line may break. Its license is in LICENSE-UNICODE.",
    ]
    for line in (data / "LineBreakTest.txt").read_text(encoding="utf-8").splitlines():
        line = line.split("#")[0].strip()
        if line:
            words = line.replace("÷", "/").replace("×", "").split()
            # No break before the text and one after it, always.
            assert words[0] != "/" and words[-1] == "/", line
            lines.append(" ".join(words[:-1]))
    CASES.parent.mkdir(parents=True, exist_ok=True)
    CASES.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{CASES.name}: {len(lines) - 2} cases")


def main():
    data = pathlib.Path(sys.argv[1])
    version = re.match(r"# DerivedLineBreak-(\S+)\.txt", (data / "DerivedLineBreak.txt").read_text(encoding="utf-8")).group(1)
    write_table(data, version)
    write_cases(data, version)


if __name__ == "__main__":
    main()
