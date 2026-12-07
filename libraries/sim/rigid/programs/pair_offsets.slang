// Exclusive scan in canonical body order. Each lane owns a consecutive block.
struct Inputs { uint body_count; uint lanes; uint capacity; };
groupshared uint blockCount[64];

uint addPairs(uint left, uint right) {
    return left + min(right, 0xffffffffu - left);
}

void compute(ComputeContext ctx, Inputs inputs) {
    uint lane = ctx.id.x;
    if (ccd_status_load(RIGID_FAIL_TICK) != 0xffffffff) {
        // Count stopped on a bad traversal. Suppress emit and all pair readers.
        if (lane == 0) remaining_store(0, 0.);
        return;
    }
    if (remaining_load(0) <= 0.) return;
    uint lanes = max(1u, inputs.lanes);
    uint block = (inputs.body_count + lanes - 1) / lanes;
    uint first = min(lane * block, inputs.body_count);
    uint end = min(first + block, inputs.body_count);
    uint sum = 0;
    for (uint body = first; body < end; ++body) sum = addPairs(sum, counts_load(body));
    blockCount[lane] = sum;
    if (lanes > 1) GroupMemoryBarrierWithGroupSync();
    uint offset = 0;
    for (uint i = 0; i < lane; ++i) offset = addPairs(offset, blockCount[i]);
    for (uint body = first; body < end; ++body) {
        offsets_store(body, offset);
        offset = addPairs(offset, counts_load(body));
    }
    if (lane + 1 == lanes) {
        required_store(0, offset);
        // Stop before emission or any pair reader. A growable physical
        // shortfall rolls back this receipt with the rest of the tick.
        if (offset > min(pair_a_count, min(inputs.capacity, capacities_load(0)))) {
            ccd_status_store(RIGID_FAIL_TICK, ctx.frame);
            ccd_status_store(RIGID_FAIL_BODY, 0xffffffff);
            ccd_status_store(RIGID_FAIL_CODE, 0);
            ccd_status_store(RIGID_FAIL_REQUIRED, offset);
            remaining_store(0, 0.);
        }
    }
}
