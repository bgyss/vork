import vork;

struct Inputs {
    Attribute<float3> tint;
};

float grain(float2 cell) {
    float3 p = frac(float3(cell.x, cell.y, cell.x) * float3(0.1031, 0.1137, 0.13787));
    p += dot(p, p.yzx + 19.19);
    return frac((p.x + p.y) * p.z);
}

// Value and two partial derivatives of world-space soil noise.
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

Closure surface(ShadingContext context, Inputs inputs) {
    Closure material = {};
    float3 p = context.POSITION;
    float3 n = normalize(context.NORMAL);
    float exposed = 1 - smoothstep(0.58, 0.94, n.y);
    float3 rock_u = float3(0.081, -0.014, 0.051);
    float3 rock_v = float3(0.018, 0.112, -0.062);
    float2 rock_uv = float2(dot(p, rock_u), dot(p, rock_v));
    float3 outcrop = earth(rock_uv);
    float3 fracture = earth(rock_uv * float2(1.55, 2.4) + 22.3);
    float3 gradient = exposed * (0.31 * (outcrop.y * rock_u + outcrop.z * rock_v)
        + 0.14 * (fracture.y * 1.55 * rock_u + fracture.z * 2.4 * rock_v));
    float contrast = exposed * (0.24 * (outcrop.x - 0.5) + 0.14 * (fracture.x - 0.5));
    float3 patches = earth(p.xz * 0.68 + 7.3);
    float3 grains = earth(p.xz * 4.1 + 16.8);
    float3 fines = earth(p.xz * 17.4 + 2.6);
    float2 relief = (0.045 * patches.yz + 0.14 * grains.yz + 0.114 * fines.yz);
    gradient += float3(relief.x, 0, relief.y);
    contrast += (0.47 * (patches.x - 0.5) + 0.45 * (grains.x - 0.5)
                + 0.17 * (fines.x - 0.5));
    float3 tangent_gradient = gradient - n * dot(n, gradient);
    material.geometry_normal = normalize(n - tangent_gradient);
    material.base_color = read_attribute(inputs.tint, context).value * (1 + contrast);
    material.specular_roughness = lerp(0.92, 0.75, exposed);
    return material;
}
