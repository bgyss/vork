import std.color;
import std.grid;
struct Inputs {
    FloatGrid density;
    FloatGrid temperature;
    float extinction = 1.6;
    FloatGrid flame;
    float ambient = 293.15;
};
MediumCoefficients medium(MediumContext ctx, Inputs i) {
    float d = max(sample_grid(i.density,ctx.position),0.);
    float heat = max(sample_grid(i.temperature,ctx.position),0.);
    MediumCoefficients m = {};
    m.absorption = (i.extinction*.25)*d;
    m.scattering = (i.extinction*.75)*d;
    m.anisotropy = .15;
    float temperature = i.ambient + heat;
    float burning = max(sample_grid(i.flame,ctx.position),0.);
    float hot = smoothstep(800.,1200.,temperature);
    // std.color supplies unit-luminance chromaticity. Scale once, relative to 1500 K.
    float ratio = temperature / 1500.;
    m.emission = (hot * (d + burning) * ratio * ratio * ratio * ratio) * blackbody(temperature);
    return m;
}
