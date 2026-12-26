#include <metal_stdlib>
using namespace metal;

// All values are Display P3 with the sRGB curve, alpha is multiplied in.
struct Develop {
    float2 from;        // where the source texture starts in the whole image
    float2 to;          // where the result starts in the whole result
    float2 middle_from; // middles of the whole image and of the whole result
    float2 middle_to;
    float2 turn;        // cosine and sine of the angle
    int2 size;          // used part of the source texture
    int2 limit;         // used part of the result, the rest repeats its border
    float2 step;        // direction of the blur
    float saturation;
    float vibrance;
    float sharp;        // how much of the difference to add, negative for the blur itself
    float sigma;
    float noise;
    uint tone;
    uint negative;
    uint opaque;
};

constant float3 LUMA = float3(0.229, 0.692, 0.079);

// Averages neighbours of a similar brightness and colour. Noise is mostly in the colours.
kernel void clean(texture2d<float, access::read> s [[texture(0)]],
                  texture2d<float, access::write> d [[texture(1)]],
                  constant Develop &v [[buffer(0)]], uint2 at [[thread_position_in_grid]]) {
    float4 c = s.read(at);
    float l = dot(c.rgb, LUMA);
    float2 k = 0.5 / pow(float2(0.012 + 0.10 * v.noise, 0.03 + 0.25 * v.noise), 2.0);
    float3 sum = 0;
    float total = 0;
    for (int y = -3; y <= 3; y++)
        for (int x = -3; x <= 3; x++) {
            float3 q = s.read(uint2(clamp(int2(at) + int2(x, y), int2(0), v.size - 1))).rgb;
            float m = dot(q, LUMA);
            float3 chroma = (q - m) - (c.rgb - l);
            float w = exp(-float(x * x + y * y) / 8.0 - (m - l) * (m - l) * k.x - dot(chroma, chroma) * k.y);
            sum += q * w;
            total += w;
        }
    d.write(float4(sum / total, c.a), at);
}

// One direction of a Gaussian blur, two pixels with each sample.
kernel void blur(texture2d<float> s [[texture(0)]], texture2d<float, access::write> d [[texture(1)]],
                 constant Develop &v [[buffer(0)]], uint2 at [[thread_position_in_grid]]) {
    constexpr sampler linear(coord::pixel, address::clamp_to_edge, filter::linear);
    float2 p = float2(at) + 0.5, low = 0.5, high = float2(v.size) - 0.5;
    float k = 0.5 / (v.sigma * v.sigma);
    float4 sum = s.sample(linear, p, level(0));
    float total = 1;
    int n = int(ceil(3.0 * v.sigma));
    for (int i = 1; i <= n; i += 2) {
        float a = exp(-float(i * i) * k), b = exp(-float((i + 1) * (i + 1)) * k), w = a + b;
        float2 o = (float(i) + b / w) * v.step;
        sum += w * (s.sample(linear, clamp(p + o, low, high), level(0)) +
                    s.sample(linear, clamp(p - o, low, high), level(0)));
        total += 2.0 * w;
    }
    d.write(sum / total, at);
}

// Only the brightness is sharpened, so that edges get no coloured borders.
kernel void sharpen(texture2d<float, access::read> s [[texture(0)]],
                    texture2d<float, access::write> d [[texture(1)]],
                    texture2d<float, access::read> soft [[texture(2)]],
                    constant Develop &v [[buffer(0)]], uint2 at [[thread_position_in_grid]]) {
    float4 c = s.read(at);
    float a = v.opaque ? 1.0 : c.a;
    c.rgb = clamp(c.rgb + v.sharp * dot(c.rgb - soft.read(at).rgb, LUMA), 0.0, a);
    d.write(c, at);
}

static float4 cubic(float f) {
    float f2 = f * f, f3 = f2 * f;
    return float4(-0.5 * f3 + f2 - 0.5 * f, 1.5 * f3 - 2.5 * f2 + 1.0,
                  -1.5 * f3 + 2.0 * f2 + 0.5 * f, 0.5 * f3 - 0.5 * f2);
}

static float table(device const float *t, uint channel, float v) {
    float x = saturate(v) * 1023.0;
    uint i = min(uint(x), 1022u);
    return mix(t[channel * 1024 + i], t[channel * 1024 + i + 1], x - float(i));
}

// Straightening and colours.
kernel void finish(texture2d<float, access::read> s [[texture(0)]],
                   texture2d<float, access::write> d [[texture(1)]],
                   constant Develop &v [[buffer(0)]], device const float *t [[buffer(1)]],
                   uint2 at [[thread_position_in_grid]]) {
    int2 o = min(int2(at), v.limit - 1);
    float4 c;
    if (v.turn.y == 0.0) {
        c = s.read(uint2(clamp(o + int2(v.to - v.from), int2(0), v.size - 1)));
    } else {
        float2 q = float2(o) + 0.5 + v.to - v.middle_to;
        q = float2(q.x * v.turn.x + q.y * v.turn.y, q.y * v.turn.x - q.x * v.turn.y);
        q += v.middle_from - v.from - 0.5;
        float2 b = floor(q), f = q - b;
        float4 wx = cubic(f.x), wy = cubic(f.y);
        c = 0;
        for (int y = 0; y < 4; y++)
            for (int x = 0; x < 4; x++)
                c += s.read(uint2(clamp(int2(b) + int2(x - 1, y - 1), int2(0), v.size - 1))) * wx[x] * wy[y];
        c = saturate(c);
    }
    float a = v.opaque ? 1.0 : c.a;
    float3 p = a > 0.0 ? saturate(c.rgb / a) : float3(0);
    p = float3(table(t, 0, p.r), table(t, 1, p.g), table(t, 2, p.b));
    float l = dot(p, LUMA);
    float strength = max3(p.r, p.g, p.b) - min3(p.r, p.g, p.b);
    // Vibrance leaves colours that are already strong.
    p = l + (p - l) * v.saturation * (1.0 + v.vibrance * (1.0 - strength));
    if (v.tone == 2)
        p = l * float3(1.0, 0.90, 0.74) + (1.0 - l) * l * float3(0.18, 0.08, 0.0);
    if (v.negative)
        p = 1.0 - p;
    d.write(float4(saturate(p) * a, a), at);
}
