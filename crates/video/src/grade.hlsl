// [INPUT]: depends on the Params block, NV12 plane views and LUT texture that grade.rs binds
// [OUTPUT]: provides the entry points fullscreen (vs_5_0), picture (ps_5_0) and encode (ps_5_0)
// [POS]: the pixel work of grade.rs: picture makes the graded RGB image, encode lays it out as NV12
// [PROTOCOL]: Update this header on change, then check AGENTS.md

cbuffer Params : register(b0) {
    float4 uv_map;      // xy scale, zw offset: output pixel to 0..1 of the camera picture
    float4 taps;        // xy box filter taps, z chroma siting shift, w LUT strength
    float4 yuv_range;   // x luma scale, y luma offset, z chroma scale, w chroma offset
    float4 yuv_matrix;  // x Kr, y Kb, z LUT points per side
    float4 lut_min;
    float4 lut_scale;
    float4 grade[3];    // 3x4 matrix: exposure, white balance, contrast and saturation
};

Texture2D<float> luma_plane : register(t0);
Texture2D<float2> chroma_plane : register(t1);
Texture3D<float4> lut : register(t2);
Texture2D<float4> graded : register(t3);
SamplerState bilinear_clamp : register(s0);

float4 fullscreen(uint id : SV_VertexID) : SV_Position {
    float2 corner = float2((id << 1) & 2, id & 2);
    return float4(corner * float2(2, -2) + float2(-1, 1), 0, 1);
}

// ------------------------------------------------------------- camera to RGB
float3 camera_rgb(float2 uv) {
    float3 yuv = 0;
    // The taps are spread over one output pixel. At 4K they land on the four texel
    // centres, an exact 2x2 box. At 1080p the only tap lands on the texel itself.
    int2 count = int2(taps.xy);
    [loop] for (int y = 0; y < count.y; y++) {
        [loop] for (int x = 0; x < count.x; x++) {
            float2 tap = uv + ((float2(x, y) + 0.5) / taps.xy - 0.5) * uv_map.xy;
            yuv.x += luma_plane.SampleLevel(bilinear_clamp, tap, 0);
            // H.264 chroma sits on the left luma column, not between the two columns.
            yuv.yz += chroma_plane.SampleLevel(bilinear_clamp, tap + float2(taps.z, 0), 0);
        }
    }
    yuv /= taps.x * taps.y;
    float luma = yuv.x * yuv_range.x + yuv_range.y;
    float2 chroma = yuv.yz * yuv_range.z + yuv_range.w;
    float kr = yuv_matrix.x, kb = yuv_matrix.y;
    float r = luma + 2 * (1 - kr) * chroma.y;
    float b = luma + 2 * (1 - kb) * chroma.x;
    return float3(r, (luma - kr * r - kb * b) / (1 - kr - kb), b);
}

// ---------------------------------------------------------------------- LUT
// Tetrahedral: four exact loads. It keeps greys grey, which trilinear does not.
float3 apply_lut(float3 rgb) {
    float last = yuv_matrix.z - 1;
    float3 at = saturate((rgb - lut_min.xyz) * lut_scale.xyz) * last;
    int3 cell = min(int3(at), int(last) - 1);
    float3 f = at - cell;
    // Walk from the near corner to the far corner, largest fraction first.
    float3 ge = step(f.yzx, f.xyz);
    float3 lt = 1 - ge;
    int3 first = int3(min(ge, lt.zxy));
    int3 second = int3(max(ge, lt.zxy));
    float high = max(f.x, max(f.y, f.z));
    float low = min(f.x, min(f.y, f.z));
    float middle = f.x + f.y + f.z - high - low;
    return lut.Load(int4(cell, 0)).rgb * (1 - high)
         + lut.Load(int4(cell + first, 0)).rgb * (high - middle)
         + lut.Load(int4(cell + second, 0)).rgb * (middle - low)
         + lut.Load(int4(cell + 1, 0)).rgb * low;
}

float4 picture(float4 pos : SV_Position) : SV_Target {
    float3 rgb = camera_rgb(pos.xy * uv_map.xy + uv_map.zw);
    [branch] if (taps.w > 0) {
        rgb = lerp(rgb, apply_lut(rgb), taps.w);
    }
    // The LUT comes first because the controls assume a Rec.709 signal: exposure and
    // contrast need its curve and its middle grey. With a D-Log M conversion LUT the
    // signal is Rec.709 only after the LUT. This way each slider does the same thing
    // with a conversion LUT, a creative LUT or no LUT.
    float4 v = float4(rgb, 1);
    return float4(dot(grade[0], v), dot(grade[1], v), dot(grade[2], v), 1);
}

// -------------------------------------------------------------- RGB to NV12
// The target is one byte per pixel and 3/2 pictures high: Y rows, then CbCr rows.
float encode(float4 pos : SV_Position) : SV_Target {
    const float3 weights = float3(0.2126, 0.7152, 0.0722);
    float2 size;
    graded.GetDimensions(size.x, size.y);
    int2 p = int2(pos.xy);
    [branch] if (p.y < int(size.y)) {
        return (16 + 219 * dot(graded.Load(int3(p, 0)).rgb, weights)) / 255;
    }
    // Two taps on texel borders make a 1-2-1 filter around the left luma column,
    // over both rows: the position where players expect the chroma sample.
    float2 corner = float2(p.x & ~1, (p.y - int(size.y)) * 2 + 1);
    float3 rgb = 0.5 * (graded.SampleLevel(bilinear_clamp, corner / size, 0).rgb
                      + graded.SampleLevel(bilinear_clamp, (corner + float2(1, 0)) / size, 0).rgb);
    float luma = dot(rgb, weights);
    float chroma = (p.x & 1) ? (rgb.r - luma) / 1.5748 : (rgb.b - luma) / 1.8556;
    return (128 + 224 * chroma) / 255;
}
