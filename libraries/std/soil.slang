import vork;

struct Inputs {
    Attribute<float3> tint;
};

float grain(float2 cell) {
    float3 p = frac(float3(cell.x, cell.y, cell.x) * float3(0.1031, 0.1137, 0.13787));
    p += dot(p, p.yzx + 19.19);
    return frac((p.x + p.y) * p.z);
}

// Value and two partial derivatives in the sampled plane.
float3 earth(float2 p) {
    float2 cell = floor(p);
    float2 f = frac(p);
    float2 t = f * f * (3 - 2 * f);
    float2 d = 6 * f * (1 - f);
    float a = grain(cell);
    float b = grain(cell + float2(1, 0));
    float c = grain(cell + float2(0, 1));
    float e = grain(cell + 1);
    return float3(lerp(lerp(a, b, t.x), lerp(c, e, t.x), t.y),
                  lerp(b - a, e - c, t.y) * d.x,
                  lerp(c - a, e - b, t.x) * d.y);
}

// Sample the three planes and lift each derivative into world XYZ before
// blending. The caller projects the result into the surface tangent plane.
float4 soil_detail(float3 p, float3 weights, float frequency, float offset) {
    float3 along_x = earth(p.zy * frequency + (offset + 31.7));
    float3 along_y = earth(p.xz * frequency + offset);
    float3 along_z = earth(p.xy * frequency + (offset + 63.2));
    return weights.x * float4(along_x.x, 0, along_x.z, along_x.y)
         + weights.y * float4(along_y.x, along_y.y, 0, along_y.z)
         + weights.z * float4(along_z.x, along_z.y, along_z.z, 0);
}

Closure surface(ShadingContext context, Inputs inputs) {
    Closure material = {};
    float3 p = context.POSITION;
    float3 n = normalize(context.NORMAL);
    float exposed = 1 - smoothstep(0.58, 0.94, n.y);
    float3 weights = n * n;
    float4 patches = soil_detail(p, weights, 0.68, 7.3);
    float4 grains = soil_detail(p, weights, 4.1, 16.8);
    float4 fines = soil_detail(p, weights, 17.4, 2.6);
    float3 gradient = 0.045 * patches.yzw + 0.14 * grains.yzw + 0.114 * fines.yzw;
    float contrast = 0.47 * (patches.x - 0.5) + 0.45 * (grains.x - 0.5)
                   + 0.17 * (fines.x - 0.5);
    if (exposed > 0) {
        float4 outcrop = soil_detail(p, weights, 0.10, 0);
        float4 fracture = soil_detail(p, weights, 0.22, 22.3);
        gradient += exposed * (0.031 * outcrop.yzw + 0.031 * fracture.yzw);
        contrast += exposed * (0.24 * (outcrop.x - 0.5) + 0.14 * (fracture.x - 0.5));
    }
    float3 tangent_gradient = gradient - n * dot(n, gradient);
    material.geometry_normal = normalize(n - tangent_gradient);
    material.base_color = read_attribute(inputs.tint, context).value * (1 + contrast);
    material.specular_roughness = lerp(0.92, 0.75, exposed);
    return material;
}
