import vork;
// mode 0: cel bands, unlit. mode 1: bands returned as emission of a mirror-like closure (lit again).
struct Inputs { float3 paint = float3(0.8, 0.3, 0.1); float mode = 0.0; float opacity = 1.0; };
Closure surface(ShadingContext ctx, Inputs inputs) {
    Closure c = {};
    c.base_color = float3(1.0);
    c.specular_weight = 0.0;
    c.geometry_opacity = inputs.opacity;
    return c;
}
Closure lit(ShadingContext ctx, Inputs inputs, Lighting light) {
    float l = dot(light.direct, float3(0.2126, 0.7152, 0.0722));
    float3 col = inputs.paint * (l < 0.05 ? 0.3 : (l < 0.3 ? 0.65 : 1.0));
    if (inputs.mode < 0.5) { return unlit(col); }
    Closure c = {};
    c.base_weight = 0.0;
    c.specular_weight = 1.0;
    c.specular_roughness = 0.03;
    c.specular_ior = 2.0;
    c.emission_color = col;
    c.emission_luminance = 1.0;
    return c;
}
