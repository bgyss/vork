import vork;
import std.grid;

struct Inputs {
    FloatGrid density;
    FloatGrid temperature;
};

MediumCoefficients medium(MediumContext ctx, Inputs inputs) {
    float density = max(sample_grid(inputs.density, ctx.position), 0.);
    float temperature = max(sample_grid(inputs.temperature, ctx.position), 0.);
    MediumCoefficients coefficients;
    coefficients.scattering = density * float3(.65, .72, .8);
    coefficients.absorption = density * .45;
    coefficients.emission = temperature * float3(1., .36, .075);
    return coefficients;
}
