import vork;
import std.procedurals;

struct Inputs {
    Attribute<float3> tint;
};

Closure surface(ShadingContext context, Inputs inputs) {
    Closure material = {};
    float3 p = context.POSITION;
    float exposed = 1 - smoothstep(0.57, 0.94, normalize(context.NORMAL).y);
    // Fade in full XYZ weathering on outcrops. The fine band carries detail
    // down vertical faces between the much larger changes in the mesh tint.
    float weathering = 0;
    if (exposed > 0) {
        NoiseOptions outcropOptions = NoiseOptions();
        outcropOptions.scale = 0.047;
        float outcrop = noise(p, outcropOptions);
        NoiseOptions mineralOptions = NoiseOptions();
        mineralOptions.scale = 0.19;
        mineralOptions.detail = 1.0;
        float mineral = noise(p, mineralOptions);
        NoiseOptions flecksOptions = NoiseOptions();
        flecksOptions.scale = 1.4;
        flecksOptions.detail = 1.0;
        float flecks = noise(p + float3(17, 31, 13), flecksOptions);
        weathering = 0.18 * (outcrop - 0.5) + 0.15 * (mineral - 0.5) + 0.24 * (flecks - 0.5);
    }
    material.base_color = read_attribute(inputs.tint, context).value * (1 + exposed * weathering);
    material.specular_roughness = lerp(0.94, 0.74, exposed);
    return material;
}
