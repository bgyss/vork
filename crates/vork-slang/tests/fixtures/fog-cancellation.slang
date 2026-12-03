struct Inputs { float scale; };

MediumCoefficients medium(MediumContext ctx, Inputs i) {
    MediumCoefficients m = {};
    float d = exp(-ctx.world_position.y);
    float p = i.scale * d;
    m.absorption = float3((p + d) - p);
    return m;
}
