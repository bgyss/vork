import std.grid;
struct Inputs {
    FloatGrid density;
    FloatGrid temperature;
    float extinction = 1.6;
    float3 emission = float3(18.,4.,.35);
};
MediumCoefficients medium(MediumContext ctx, Inputs i) {
    float d = max(sample_grid(i.density,ctx.position),0.);
    float heat = max(sample_grid(i.temperature,ctx.position),0.);
    MediumCoefficients m = {};
    m.absorption = (i.extinction*.25)*d;
    m.scattering = (i.extinction*.75)*d;
    m.anisotropy = .15;
    float h = max(heat-500.,0.)/1200.;
    m.emission = i.emission*h*h*h;
    return m;
}
