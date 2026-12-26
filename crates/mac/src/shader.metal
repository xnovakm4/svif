#include <metal_stdlib>
using namespace metal;

// Texel position of a screen pixel: o + pos.x * dx + pos.y * dy. It carries zoom, position
// and orientation. Texel centres are at k + 0.5.
struct View {
    float2 o;
    float2 dx;
    float2 dy;
    int2 size;    // real image size; the texture may be padded
    float lod;
    uint row;     // buffer variants: pixels per row
    uint taps;    // buffer variants: box samples per axis
    uint pad;
};

vertex float4 vs(uint i [[vertex_id]]) {
    return float4(i == 1 ? 3.0 : -1.0, i == 2 ? 3.0 : -1.0, 0.0, 1.0);
}

static float2 source(float4 p, constant View &v) { return v.o + p.x * v.dx + p.y * v.dy; }

// Reduced image. Transparent images are premultiplied, so ignoring alpha puts them on black.
fragment float4 fs_linear(float4 p [[position]], constant View &v [[buffer(0)]],
                          texture2d<float> t [[texture(0)]]) {
    constexpr sampler s(coord::normalized, address::clamp_to_edge, filter::linear, mip_filter::linear);
    float2 q = clamp(source(p, v), float2(0.5), float2(v.size) - 0.5);
    return float4(t.sample(s, q / float2(t.get_width(), t.get_height()), level(v.lod)).rgb, 1.0);
}

fragment float4 fs_nearest(float4 p [[position]], constant View &v [[buffer(0)]],
                           texture2d<float, access::read> t [[texture(0)]]) {
    int2 q = clamp(int2(floor(source(p, v))), int2(0), v.size - 1);
    return float4(t.read(uint2(q)).rgb, 1.0);
}

// Something drawn over the picture, alpha is multiplied in before the curve.
fragment float4 fs_over(float4 p [[position]], constant View &v [[buffer(0)]],
                        texture2d<float> t [[texture(0)]]) {
    constexpr sampler s(coord::pixel, address::clamp_to_edge, filter::linear);
    float4 c = t.sample(s, source(p, v), level(0));
    if (c.a <= 0.0)
        return float4(0.0);
    float3 l = saturate(c.rgb / c.a);
    l = select(pow((l + 0.055) / 1.055, 2.4), l / 12.92, l <= 0.04045);
    return float4(l * c.a, c.a);
}

fragment float4 fs_fill(float4 p [[position]], constant float4 &c [[buffer(0)]]) { return c; }

// Catmull-Rom weights, they sum to 1.
static float4 cubic(float f) {
    float f2 = f * f, f3 = f2 * f;
    return float4(-0.5 * f3 + f2 - 0.5 * f, 1.5 * f3 - 2.5 * f2 + 1.0,
                  -1.5 * f3 + 2.0 * f2 + 0.5 * f, 0.5 * f3 - 0.5 * f2);
}

fragment float4 fs_bicubic(float4 p [[position]], constant View &v [[buffer(0)]],
                           texture2d<float, access::read> t [[texture(0)]]) {
    float2 q = source(p, v) - 0.5, b = floor(q), f = q - b;
    float4 wx = cubic(f.x), wy = cubic(f.y);
    float3 c = 0;
    for (int y = 0; y < 4; y++)
        for (int x = 0; x < 4; x++)
            c += t.read(uint2(clamp(int2(b) + int2(x - 1, y - 1), int2(0), v.size - 1))).rgb * wx[x] * wy[y];
    return float4(saturate(c), 1.0);
}

// Images over the texture size limit are read straight from the decoded RGBA buffer.
static float3 linear_light(float3 c) {
    return select(pow((c + 0.055) / 1.055, 2.4), c / 12.92, c <= 0.04045);
}

static float3 pixel(device const uchar4 *d, constant View &v, int2 q) {
    q = clamp(q, int2(0), v.size - 1);
    return linear_light(float3(d[ulong(q.y) * v.row + q.x].xyz) / 255.0);
}

// Box filter over the footprint of one screen pixel. One tap is a plain nearest read.
fragment float4 fs_buffer(float4 p [[position]], constant View &v [[buffer(0)]],
                          device const uchar4 *d [[buffer(1)]]) {
    float3 c = 0;
    float2 s = source(p, v);
    for (uint y = 0; y < v.taps; y++)
        for (uint x = 0; x < v.taps; x++) {
            float2 k = (float2(x, y) + 0.5) / float(v.taps) - 0.5;
            c += pixel(d, v, int2(floor(s + k.x * v.dx + k.y * v.dy)));
        }
    return float4(c / float(v.taps * v.taps), 1.0);
}
