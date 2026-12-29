#!/usr/bin/env python3
"""Writes the models that find words in Thai, Lao, Khmer and Burmese, from ICU4X's.

    python scripts/word-models.py <file>

The file is `data/segmenter_lstm_auto_v1.rs.data` of the crate icu_segmenter_data (https://crates.io/crates/icu_segmenter_data),
Unicode's own, whose license is in glyphux-gpu's LICENSE-UNICODE. Its numbers are floats of 32 bits: here they are bytes, each
row of a matrix with a scale of its own, which finds the same words but for about one in a hundred. Run glyphux-gpu's tests
afterwards: they compare words with those ICU4X finds.
"""

import ast
import pathlib
import re
import struct
import sys

OUT = pathlib.Path(__file__).resolve().parent.parent / "crates" / "glyphux-gpu" / "src" / "paragraph" / "linebreak" / "words.bin"
EMBEDDING, UNITS, GATES = 40, 27, 4
# The models in the file's order, and in ours.
MODELS = ["burmese", "khmer", "lao", "thai"]
ORDER = ["thai", "lao", "khmer", "burmese"]


def rows(data, width):
    """Floats, as a scale and `width` bytes for each row."""
    floats = [value for (value,) in struct.iter_unpack("<f", data)]
    assert len(floats) % width == 0
    out = b""
    for at in range(0, len(floats), width):
        row = floats[at : at + width]
        scale = max(map(abs, row)) / 127
        out += struct.pack("<f", scale) + struct.pack(f"{width}b", *(round(value / scale) for value in row))
    return out


def letters(keys, places):
    """The characters a model knows, from its map: their places are in their own order."""
    count = struct.unpack_from("<H", keys)[0]
    starts = [0, *struct.unpack_from(f"<{count - 1}H", keys, 2)]
    text = keys[2 * count :]
    of = [text[a:b].decode() for a, b in zip(starts, [*starts[1:], len(text)])]
    assert all(len(key) == 1 for key in of) and of == sorted(of)
    assert places == struct.pack(f"<{count}H", *range(count))
    return [ord(key) for key in of]


def main():
    text = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
    text = text[text.index("const VALUES") :]
    data = [ast.literal_eval(m.group()) for m in re.finditer(r'b"(?:[^"\\]|\\.)*"', text)]
    each = len(data) // len(MODELS)
    models = {name: data[i * each : (i + 1) * each] for i, name in enumerate(MODELS)}
    out = b""
    for name in ORDER:
        keys, places, embedding, fw, fu, fb, bw, bu, bb, time, bias = models[name]
        known = letters(keys, places)
        runs = []
        for c in known:
            if runs and runs[-1][1] + 1 == c:
                runs[-1][1] = c
            else:
                runs.append([c, c])
        print(f"{name}: {len(known)} letters,", ", ".join(f"{a:x}..={b:x}" for a, b in runs))
        # The last row is for a character that isn't known, which a word never has here.
        out += rows(embedding, EMBEDDING)[: len(known) * (EMBEDDING + 4)]
        for w, u, b in [(fw, fu, fb), (bw, bu, bb)]:
            assert len(b) == GATES * UNITS * 4
            out += rows(w, EMBEDDING) + rows(u, UNITS) + b
        out += rows(time, UNITS) + bias
    OUT.write_bytes(out)
    print(f"{OUT.name}: {len(out)} bytes")


if __name__ == "__main__":
    main()
