// Artwork filtering in sRGB. Intermediates contain premultiplied alpha;
// the opaque result is copied directly into the ordinary image atlas.
cbuffer ImageEffectParams : register(b2) {
    float2 effect_size;
    float2 effect_padded_size;
    float2 effect_crop;
    float2 effect_direction;
    float effect_padding;
    float effect_scale;
    float effect_saturation;
    uint effect_taps;
    float4 effect_background;
    float4 effect_kernel[257]; // offset, normalized weight
};

struct ImageEffectVertex {
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

ImageEffectVertex image_crop_vertex(uint vertex_id : SV_VertexID) {
    ImageEffectVertex result;
    result.uv = float2((vertex_id << 1) & 2, vertex_id & 2);
    result.position = float4(result.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return result;
}
ImageEffectVertex image_blur_vertex(uint id : SV_VertexID) { return image_crop_vertex(id); }
ImageEffectVertex image_finish_vertex(uint id : SV_VertexID) { return image_crop_vertex(id); }
ImageEffectVertex image_mask_vertex(uint id : SV_VertexID) { return image_crop_vertex(id); }

float cubic_near(float t) { return t * (t * ((-21.0 / 18.0) * t + 27.0 / 18.0) + 9.0 / 18.0) + 1.0 / 18.0; }
float cubic_far(float t) { return t * t * ((7.0 / 18.0) * t - 6.0 / 18.0); }

// Match tiny-skia's high-quality cubic filter in premultiplied space.
// Return straight alpha for GPUI's ordinary image sprite blending.
float4 mask_sample(float2 uv) {
    uint width, height;
    t_sprite.GetDimensions(width, height);
    float2 p = uv * float2(width, height) - 0.5;
    int2 base = int2(floor(p));
    float2 f = frac(p);
    float4 wx = float4(cubic_far(1-f.x), cubic_near(1-f.x), cubic_near(f.x), cubic_far(f.x));
    float4 wy = float4(cubic_far(1-f.y), cubic_near(1-f.y), cubic_near(f.y), cubic_far(f.y));
    float4 color = 0;
    [unroll] for (int y = 0; y < 4; ++y) {
        [unroll] for (int x = 0; x < 4; ++x) {
            int2 at = clamp(base + int2(x-1, y-1), int2(0,0), int2(width-1,height-1));
            float4 sample = t_sprite.Load(int3(at,0));
            sample.rgb = round(sample.rgb * sample.a * 255) / 255;
            color += sample * wx[x] * wy[y];
        }
    }
    color.a = saturate(color.a);
    color.rgb = clamp(color.rgb, 0, color.a);
    return float4(color.a > 0 ? color.rgb / color.a : 0, color.a);
}

float4 image_mask_fragment(ImageEffectVertex input) : SV_Target {
    float2 source = (input.uv - 0.5) * effect_crop + 0.5;
    float4 color = mask_sample(source);
    float opacity = effect_kernel[effect_taps - 1].y;
    [loop] for (uint i = 1; i < effect_taps; ++i) {
        float2 left = effect_kernel[i - 1].xy;
        float2 right = effect_kernel[i].xy;
        if (input.uv.x <= right.x) {
            opacity = lerp(left.y, right.y, saturate((input.uv.x - left.x) / (right.x - left.x)));
            break;
        }
    }
    return float4(color.rgb, color.a * opacity);
}

float4 image_crop_fragment(ImageEffectVertex input) : SV_Target {
    float2 p = (input.uv * effect_padded_size - effect_padding) / effect_size;
    float2 source = (p - 0.5) * effect_crop / effect_scale + 0.5;
    float margin = (effect_scale - 1) * 0.5;
    if (any(p < -margin) || any(p > 1 + margin)) return 0;
    float4 color = t_sprite.Sample(s_sprite, source);
    return float4(color.rgb * color.a, color.a);
}

float4 image_blur_fragment(ImageEffectVertex input) : SV_Target {
    float4 color = t_sprite.Sample(s_sprite, input.uv) * effect_kernel[0].y;
    [loop] for (uint i = 1; i < effect_taps; ++i) {
        float2 offset = effect_direction * effect_kernel[i].x;
        color += (t_sprite.Sample(s_sprite, input.uv + offset)
                + t_sprite.Sample(s_sprite, input.uv - offset)) * effect_kernel[i].y;
    }
    return color;
}

float4 image_finish_fragment(ImageEffectVertex input) : SV_Target {
    float2 uv = (input.uv * effect_size + effect_padding) / effect_padded_size;
    float4 color = t_sprite.Sample(s_sprite, uv);
    float3 straight = color.a > 0 ? color.rgb / color.a : 0;
    float gray = dot(straight, float3(0.213, 0.715, 0.072));
    straight = saturate(gray + (straight - gray) * effect_saturation);
    return float4(straight * color.a + effect_background.rgb * (1 - color.a), 1);
}
