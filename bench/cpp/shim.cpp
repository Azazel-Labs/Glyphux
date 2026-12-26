// A small C interface to msdfgen's core, for the bench.
#include "msdfgen.h"

using namespace msdfgen;

extern "C" {

struct BenchEdge {
    int contour; // edges of one contour follow each other
    int order;   // 1 = line, 2 = quadratic, 3 = cubic
    int color;
    int pad;
    double p[8];
};

Shape *bench_shape_new(const BenchEdge *edges, size_t count) {
    Shape *shape = new Shape;
    int current = -1;
    for (size_t i = 0; i < count; ++i) {
        const BenchEdge &e = edges[i];
        if (e.contour != current) {
            shape->addContour();
            current = e.contour;
        }
        const double *p = e.p;
        const Point2 a(p[0], p[1]), b(p[2], p[3]), c(p[4], p[5]), d(p[6], p[7]);
        const EdgeColor color = (EdgeColor) e.color;
        Contour &contour = shape->contours.back();
        if (e.order == 1)
            contour.addEdge(EdgeHolder(a, b, color));
        else if (e.order == 2)
            contour.addEdge(EdgeHolder(a, b, c, color));
        else
            contour.addEdge(EdgeHolder(a, b, c, d, color));
    }
    return shape;
}

void bench_shape_free(Shape *shape) {
    delete shape;
}

// What msdfgen's command line tool does to a glyph before it generates.
void bench_shape_prepare(Shape *shape, double bounds[4]) {
    shape->normalize();
    edgeColoringSimple(*shape, 3.0, 0);
    const Shape::Bounds b = shape->getBounds();
    bounds[0] = b.l, bounds[1] = b.b, bounds[2] = b.r, bounds[3] = b.t;
}

// channels: 1 = SDF, 3 = MSDF, 4 = MTSDF. Row 0 is the bottom.
void bench_generate(const Shape *shape, int channels, int w, int h, double scale, double tx, double ty, double range,
                    int overlap, int correct, float *out) {
    const SDFTransformation t(Projection(Vector2(scale), Vector2(tx, ty)), Range(range));
    MSDFGeneratorConfig config((bool) overlap);
    if (!correct)
        config.errorCorrection.mode = ErrorCorrectionConfig::DISABLED;
    if (channels == 1)
        generateSDF(BitmapSection<float, 1>(out, w, h), *shape, t, config);
    else if (channels == 3)
        generateMSDF(BitmapSection<float, 3>(out, w, h), *shape, t, config);
    else
        generateMTSDF(BitmapSection<float, 4>(out, w, h), *shape, t, config);
}

// An MSDF the way the command line tool makes it without Skia: overlap support, then the
// scanline pass that fixes the signs, then error correction without the distance check.
void bench_generate_like_cli(const Shape *shape, int w, int h, double scale, double tx, double ty, double range,
                             float *scratch, unsigned char *out) {
    const SDFTransformation t(Projection(Vector2(scale), Vector2(tx, ty)), Range(range));
    const BitmapSection<float, 3> field(scratch, w, h);
    MSDFGeneratorConfig config(true), after(true);
    config.errorCorrection.mode = ErrorCorrectionConfig::DISABLED;
    after.errorCorrection.distanceCheckMode = ErrorCorrectionConfig::DO_NOT_CHECK_DISTANCE;
    generateMSDF(field, *shape, t, config);
    distanceSignCorrection(field, *shape, t, FILL_NONZERO);
    msdfErrorCorrection(field, *shape, t, after);
    for (int i = 0; i < 3 * w * h; ++i)
        out[i] = pixelFloatToByte(scratch[i]);
}

}
