# Paragraph line metrics

`Span::line_height` supplies an absolute line height in pixels. When it is absent,
the span uses its font's natural line height times `ParagraphStyle::line_spacing`.
Each run contributes its ascent and descent plus half of the remaining leading on
each side. The line takes the largest extent above and below its shared baseline.
Those extents can come from different runs: two runs with a 30px line height can
produce a line taller than 30px when their font sizes differ.

`ParagraphStyle::strut` supplies the containing block's minimum baseline extents on
every line, including empty lines. Construct it with `LineStrut::new(ascent,
descent, height)`, with font ascent and positive descent scaled to pixels. A strut
does not draw a glyph or occupy horizontal space. It is independent of which
inline run happens to start the paragraph. Without an explicit strut, boxes and
raised text retain the existing first-span fallback.

This follows [CSS line-height and half-leading](https://www.w3.org/TR/CSS22/visudet.html#line-height).
Glyph outlines can extend outside a short line box; line metrics do not clip them.
`vertical_align` moves each run's own line box before the line's extents are
combined. Top and bottom alignment then expand the line as needed.

The direct `ascii_line` and `ascii_line_into` APIs retain their single-font,
relative-spacing contract. `ascii_line_into_with_metrics` accepts the final union
of run and strut extents and emits glyphs directly at that baseline. Paragraph
layout's ASCII shortcut and general path both apply the same absolute metrics.
