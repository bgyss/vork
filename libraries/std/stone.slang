import vork;

struct Inputs {
    Attribute<float3> tint;
};

float mineral_hash(float3 cell) {
    float3 p = frac(cell * float3(0.1031, 0.11369, 0.13787));
    p += dot(p, p.yzx + 19.19);
    return frac((p.x + p.y) * p.z);
}

float4 mineral(float3 p) {
    float3 c = floor(p);
    float3 f = frac(p);
    float3 t = f*f*(3 - 2*f);
    float3 d = 6*f*(1 - f);
    float4 low = float4(mineral_hash(c), mineral_hash(c + float3(0, 1, 0)),
                        mineral_hash(c + float3(0, 0, 1)), mineral_hash(c + float3(0, 1, 1)));
    float4 high = float4(mineral_hash(c + float3(1, 0, 0)), mineral_hash(c + float3(1, 1, 0)),
                         mineral_hash(c + float3(1, 0, 1)), mineral_hash(c + 1));
    float4 along_x = lerp(low, high, t.x);
    float4 dx = high - low;
    float2 along_y = lerp(along_x.xz, along_x.yw, t.y);
    return float4(lerp(along_y.x, along_y.y, t.z),
                  lerp(lerp(dx.x, dx.y, t.y), lerp(dx.z, dx.w, t.y), t.z) * d.x,
                  lerp(along_x.y - along_x.x, along_x.w - along_x.z, t.z) * d.y,
                  (along_y.y - along_y.x) * d.z);
}

Closure surface(ShadingContext context, Inputs inputs) {
    Closure material = {};
    float3 world = context.POSITION;
    float3 n = normalize(context.NORMAL);
    float3 p = world_to_object(context, world);
    float weather = mineral(4.6*p + 11.7).x;
    float4 crystal_sample = mineral(17.0*p + 2.8);
    float4 grain_sample = mineral(42.0*p + 9.2);
    float crystal = crystal_sample.x;
    float grain = grain_sample.x;
    // Break and bend the vein in the same local volume as the mineral detail.
    // It follows the stone around the side as the instance rotates.
    float seam = abs(sin(dot(p, float3(8.7, 19.3, 7.2)) + 5.0*weather + 0.7*crystal));
    float vein = (1-smoothstep(0.06, 0.27, seam))
        * smoothstep(0.54, 0.80, crystal) * smoothstep(0.30, 0.58, weather);
    float3 tint = read_attribute(inputs.tint, context).value;
    float3 stone = tint * (0.48 + 0.72*weather + 0.39*crystal + 0.20*grain) + vein*0.10;
    float growth = smoothstep(0.56, 0.73, weather + 0.32*(crystal-0.5) + 0.17*(grain-0.5))
        * smoothstep(0.05, 0.85, n.y);
    float moss = smoothstep(0.40, 0.65, mineral(world*0.61).x);
    float3 lichen = lerp(float3(0.25, 0.27, 0.19), float3(0.078, 0.118, 0.032), moss);
    stone = lerp(stone, lichen * (0.68 + 0.49*grain), growth*0.72);
    float3 local_n = world_normal_to_object(context, n);
    float3 relief = (0.095*crystal_sample.yzw + 0.047*grain_sample.yzw);
    material.geometry_normal = object_normal_to_world(context,
                                    local_n - (relief - local_n*dot(local_n, relief)));
    material.base_color = stone;
    material.specular_roughness = 0.78 + 0.10*crystal;
    return material;
}
