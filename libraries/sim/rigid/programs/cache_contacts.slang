// Save the completed impulse generation before the next broad phase overwrites
// pair rows. A failed broad phase leaves the last complete generation intact.
struct Inputs { uint pair_capacity; uint pair_lanes; };
float3 rotateAnchor(float4 q, float3 v) {
    float3 t = 2 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

void processPair(float tickDuration, uint row, Inputs inputs) {
    PairPose pose = samplePairPose(pair_a_load(row), pair_b_load(row), tickDuration);
    cached_deferred_store(row,deferred_load(row));
    cached_a_store(row, pair_a_load(row));
    cached_b_store(row, pair_b_load(row));
    cached_kind_store(row, witness_kind_load(row));
    cached_normal_store(row, normal_load(row));
    if (witness_kind_load(row) <= 2)
        cached_axes_store(row,uint3(asuint(separation_load(row)),feature_a_load(row),feature_b_load(row)));
    cached_constraint_count_store(row, contact_count_load(row));
    uint contacts = speculative_load(row) != 1 ? contact_count_load(row) : 0;
    cached_contacts_store(row, contacts);
    if (contacts == 0) return;
    bool retained = speculative_load(row)==2;
    cached_patch_kind_store(row,retained ? patch_kind_load(row) : witness_kind_load(row));
    cached_patch_normal_store(row,retained ? patch_normal_load(row) : normal_load(row));
    uint a = pair_a_load(row), b = pair_b_load(row);
    float4 qa = pairRotation(pose, a), qb = pairRotation(pose, b);
    for (uint j = 0; j < contacts; ++j) {
        uint slot = 4 * row + j;
        cached_local_a_store(slot, retained ? anchor_a_load(slot) : rotateAnchor(float4(-qa.xyz, qa.w), anchor_a_load(slot) - pairCentre(pose, a)));
        cached_local_b_store(slot, retained ? anchor_b_load(slot) : rotateAnchor(float4(-qb.xyz, qb.w), anchor_b_load(slot) - pairCentre(pose, b)));
        cached_feature_in_store(slot, feature_in_load(slot));
        cached_feature_out_store(slot, feature_out_load(slot));
        cached_normal_impulse_store(slot, normal_impulse_load(slot));
        cached_tangent_impulse_store(slot, tangent_impulse_load(slot));
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    if (ctx.id.x == 0) cached_count_store(0, count);
    for (uint pair = ctx.id.x; pair < count; pair += inputs.pair_lanes)
        processPair(ctx.dt, pair, inputs);
}
