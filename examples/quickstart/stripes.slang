// Diagonal paint stripes in world space.
import vork;

struct Inputs {
    float3 paint = float3(0.85, 0.32, 0.08);
    float frequency = 4.0;
};

Closure surface(ShadingContext ctx, Inputs inputs) {
    float stripe = frac((ctx.POSITION.x + ctx.POSITION.y) * inputs.frequency);
    Closure c = {};
    c.base_color = stripe < 0.6 ? inputs.paint : float3(0.035, 0.055, 0.10);
    c.specular_roughness = 0.42;
    return c;
}
