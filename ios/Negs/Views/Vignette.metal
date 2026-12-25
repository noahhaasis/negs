#include <metal_stdlib>
#include <SwiftUI/SwiftUI_Metal.h>
using namespace metal;

// The post-crop vignette as exported (spektrafilm-io vignette.rs,
// display_present.wgsl; Android Presentation.kt's AGSL): linear light,
// inside `rect` (the photograph on screen, in points) only.

static float decodeSrgb(float c) { return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4); }
static float encodeSrgb(float c) {
    float x = clamp(c, 0.0, 1.0);
    return x <= 0.0031308 ? x * 12.92 : 1.055 * pow(x, 1.0 / 2.4) - 0.055;
}

[[ stitchable ]] half4 vignette(float2 position, half4 color, float4 rect, float4 vig) {
    float2 uv = (position - rect.xy) / max(rect.zw, float2(1.0));
    if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0 || color.a <= 0.0) { return color; }
    float nx = uv.x * 2.0 - 1.0;
    float ny = uv.y * 2.0 - 1.0;
    float amount = clamp(vig.x / 100.0, -1.0, 1.0);
    float mid = clamp(vig.y / 100.0, 0.0, 1.0);
    float rnd = clamp(vig.z / 100.0, -1.0, 1.0);
    float fth = clamp(vig.w / 100.0, 0.0, 1.0);
    float d;
    if (rnd >= 0.0) {
        float longS = max(rect.z, rect.w);
        float sx = 1.0 + (rect.z / longS - 1.0) * rnd;
        float sy = 1.0 + (rect.w / longS - 1.0) * rnd;
        float dx = nx * sx;
        float dy = ny * sy;
        d = sqrt(dx * dx + dy * dy) / sqrt(sx * sx + sy * sy);
    } else {
        float rt = -rnd;
        float p = 2.0 + 14.0 * rt * rt;
        float invP = 1.0 / p;
        float ax = abs(nx);
        float ay = abs(ny);
        d = (ax == 0.0 && ay == 0.0) ? 0.0 : pow(pow(ax, p) + pow(ay, p), invP) * pow(2.0, -invP);
    }
    float rMid = 0.25 + 0.71 * mid;
    float rIn = rMid * (1.0 - fth);
    float rOut = max(rMid + 0.75 * fth, rIn + 0.001);
    float mt = clamp((d - rIn) / (rOut - rIn), 0.0, 1.0);
    float mask = mt * mt * (3.0 - 2.0 * mt);
    float vt = clamp(abs(amount) * mask, 0.0, 1.0);
    float a = float(color.a);
    float3 lin = float3(decodeSrgb(float(color.r) / a), decodeSrgb(float(color.g) / a), decodeSrgb(float(color.b) / a));
    if (amount < 0.0) {
        lin *= pow(1.0 - vt, 2.4);
    } else {
        lin += (float3(1.0) - lin) * pow(vt, 2.4);
    }
    return half4(half3(encodeSrgb(lin.r), encodeSrgb(lin.g), encodeSrgb(lin.b)) * color.a, color.a);
}
