import vork;
struct Inputs { Geometry body; };

void compute(ComputeContext ctx, Inputs inputs) {
    uint point = ctx.id.x;
    if (point >= rest_count) return;
    uint root = strand_load(point);
    uint4 indices = joints_load(root);
    float4 influence = weights_load(root);
    float3 p = rest_load(point);
    float3 posed = float3(0.);
    for (uint slot = 0; slot < 4; ++slot) {
        if (influence[slot] > 0.)
            posed += influence[slot] * geometry_skin_point(inputs.body, indices[slot], p);
    }
    posed_store(point, posed);
}
