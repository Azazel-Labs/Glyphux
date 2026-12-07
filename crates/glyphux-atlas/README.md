# glyphux-atlas

Font atlas generation on top of [glyphux](../glyphux): charsets, glyph boxes, MaxRects / skyline
packing, parallel SDF / PSDF / MSDF / MTSDF / mask generation and JSON / CSV layouts in
[msdf-atlas-gen](https://github.com/Chlumsky/msdf-atlas-gen)'s format. See the workspace
[README](../../README.md) for details and the `glyphux-atlas` command line tool in `glyphux-cli`.

Kerning export takes the pairs of the font's GPOS `kern` feature as a shaper applies them
to Latin text, glyph pairs and class pairs alike, and lists every alias of a character that
maps to the same glyph. Fonts without a GPOS `kern` feature use horizontal legacy `kern`
pairs, combining additive and override subtables; their class-based pairs are queried up to
`CLASS_KERNING_LIMIT` glyphs. Contextual positioning requires a text shaper and is not in
the static pair list.

Color emoji baking lives in `glyphux_atlas::color`. Compile `ColorField` values,
pack them with `BakedColorAtlas::build(&fields, ColorAtlasConfig::default())`, and
write a portable bundle with `atlas.write(path)`. The atlas also provides
read-only pages, named buffers and typed glyph metadata for direct integration.
See the [color atlas format](../../docs/color-atlas-format.md) for the Rust API,
offline CLI and shader bindings.
