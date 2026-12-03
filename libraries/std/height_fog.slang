import vork;

struct Inputs {
    [InputRange(0.0, 3.402823466e38, true, true)] float density = 0.01;
    [InputRange(0.0, 3.402823466e38, true, true)] float falloff = 0.1;
    float base_height = 0;
    [InputRange(0.0, 3.402823466e38, true, true)] float density2 = 0;
    [InputRange(0.0, 3.402823466e38, true, true)] float falloff2 = 0;
    float base_height2 = 0;
    [InputRange(0.0, 3.402823466e38, true, true)] float3 color = float3(1);
    [InputRange(0.0, 3.402823466e38, true, true)] float3 absorption_color = float3(0);
    [InputRange(0.0, 3.402823466e38, true, true)] float3 color2 = float3(1);
    [InputRange(0.0, 3.402823466e38, true, true)] float3 absorption_color2 = float3(0);
    [InputRange(0.0, 3.402823466e38, true, true)] float3 emission = float3(0);
    [InputRange(-1.0, 1.0, false, false)] float anisotropy = 0;
    float diameter = 0;
};

float log_height_density(float height, float density, float falloff, float base_height) {
    if (density == 0) return asfloat(0xff800000u);
    return log(density) - (falloff == 0 ? 0 : falloff * (height - base_height));
}

float3 scaled_color(float3 coefficient, float log_density) {
    let positive = coefficient > float3(0);
    return select(positive, exp(log(select(positive, coefficient, float3(1))) + log_density), float3(0));
}

MediumCoefficients medium(MediumContext c, Inputs i) {
    float height = c.world_position.y;
    float first = log_height_density(height, i.density, i.falloff, i.base_height);
    float second = log_height_density(height, i.density2, i.falloff2, i.base_height2);
    MediumCoefficients m = {};
    m.scattering = scaled_color(i.color, first) + scaled_color(i.color2, second);
    m.absorption = scaled_color(i.absorption_color, first) + scaled_color(i.absorption_color2, second);
    m.emission = i.emission;
    m.diameter = i.diameter;
    m.anisotropy = i.anisotropy;
    return m;
}
