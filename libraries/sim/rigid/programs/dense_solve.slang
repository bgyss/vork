// One dispatch boundary orders all writes of the preceding colour. The
// overflow colours run in order within each island after the parallel batches.
struct Inputs { uint pair_capacity; uint lanes; uint colour_index; uint warm_start; uint min_rows; };

bool solving(uint root, Inputs inputs, float dt, out bool refine) {
    refine = local_sweeps_load(root)>0 && local_reset_load(root)==0 && dt+local_step_load(root)==dt;
    return local_active_load(root)!=0 && asleep_load(root)==0 && !(refine && inputs.warm_start!=0);
}

void compute(ComputeContext ctx, Inputs inputs) {
    uint count = required_load(0), c = inputs.colour_index;
    if (remaining_load(0)<=0. || count>inputs.pair_capacity || dense_counts_load(c)==0) return;
    bool refine;
    if (c == 32) {
        uint root = ctx.id.x / 64;
        if (island_size_load(root)<=inputs.min_rows || !solving(root,inputs,ctx.dt,refine)) return;
        uint first = island_first_load(root), n = colour_end_load(first);
        uint cursor=first, colour=0;
        while (cursor<first+n) {
            uint end=colour_offsets_load(first+colour++);
            for (uint i=cursor+ctx.id.x%64; i<end; i+=64)
                solvePair(ctx.dt,island_pairs_load(i),inputs.warm_start!=0,refine);
            DeviceMemoryBarrierWithGroupSync();
            cursor=end;
        }
        return;
    }
    uint pair = colour_rows_load(c * inputs.lanes + ctx.id.x);
    if (pair == 0xffffffffu) return;
    uint a = pair_a_load(pair), b = pair_b_load(pair);
    uint root = parent_load(inverse_mass_load(a) > 0 ? a : b);
    if (solving(root,inputs,ctx.dt,refine))
        solvePair(ctx.dt,pair,inputs.warm_start!=0,refine);
}
