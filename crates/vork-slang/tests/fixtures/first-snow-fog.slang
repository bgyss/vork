// World fog: a thin exponential-height haze in the air of the wood, path traced, so the low sun makes real
// shafts through the trees and near objects are fogged exactly as their depth says (replaces the compositor
// haze, which mis-fogged out-of-focus flakes: WALLS 6).
import vork;
struct Inputs {
    float density = 0.012;      // extinction per metre at y = 0
    float falloff = 0.04;       // per metre of height
    float3 albedo = float3(0.92, 0.93, 0.96);
    float g = 0.55;
};
MediumCoefficients medium(MediumContext ctx, Inputs i) {
    MediumCoefficients m;
    float d = i.density * exp(-i.falloff * (ctx.world_position.y - 0.0));
    m.scattering = i.albedo * d;
    m.absorption = (float3(1.0) - i.albedo) * d;
    m.anisotropy = i.g;
    return m;
}
