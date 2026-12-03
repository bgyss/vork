import vork;
import std.procedurals;

struct Inputs {
    Attribute<float3> tint;
};

Closure surface(ShadingContext context, Inputs inputs) {
    Closure material = {};
    float3 p = context.POSITION;
    float exposed = 1 - smoothstep(0.57, 0.94, normalize(context.NORMAL).y);
    // Vary weathering across the exposed face. Repeating a normal perturbation
    // at a fixed bed height drew apparent contour lines across entire slopes.
    float outcrop = noise(p, 0.047, 2.0);
    float mineral = noise(p, 0.19, 1.0);
    float weathering = 0.18 * (outcrop - 0.5) + 0.06 * (mineral - 0.5);
    material.base_color = read_attribute(inputs.tint, context).value * (1 + exposed * weathering);
    material.specular_roughness = lerp(0.94, 0.74, exposed);
    return material;
}
