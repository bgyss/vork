// Solve each contact patch in stable feature order. Fixed and animated bodies
// supply prescribed velocities to every dynamic island they touch.
// iterations is the least number of passes; passes continue while any row
// still changes a velocity by more than tolerance, up to iteration_limit.
// Islands above max_rows rows are solved by dense_solve instead.
struct Inputs { uint pair_capacity; uint iterations; uint iteration_limit; float tolerance; uint max_rows = 0; };
groupshared float laneChange[64];

// One complete 64-lane workgroup owns each dynamic island. A colour has
// disjoint writable bodies. Fixed bodies shared between islands are read-only.
void compute(ComputeContext ctx, Inputs inputs) {
    uint root = ctx.id.x / 64, lane = ctx.id.x % 64;
    if (remaining_load(0) <= 0. || required_load(0) > inputs.pair_capacity) return;
    uint size = island_size_load(root);
    // The wake pass assigns the same sleep state to every dynamic member.
    if (inputs.max_rows != 0 && size > inputs.max_rows) return;
    if (local_active_load(root)==0 || size == 0 || asleep_load(root) != 0) return;
    uint first = island_first_load(root), end = first + size;
    bool refine = local_sweeps_load(root)>0 && local_reset_load(root)==0 &&
        ctx.dt + local_step_load(root) == ctx.dt;
    // Refinement starts from the current velocities and accumulated patch
    // impulses. Applying the same warm-start impulse again double counts it.
    // Static friction under a heavy load path (a light block carrying a
    // tower) converges slowly in Gauss-Seidel, and the residual slip of each
    // tick accumulates as drift. Passes beyond the least count continue only
    // while the island is still changing; every lane sees the same maximum,
    // so the whole workgroup leaves the loop together.
    for (uint iteration = refine ? 1 : 0; iteration <= inputs.iteration_limit; ++iteration) {
        float change = 0.;
        for (uint colour = first; colour < end;) {
            uint next = colour_end_load(colour);
            for (uint i = colour + lane; i < next; i += 64)
                change = max(change, solvePair(ctx.dt, island_pairs_load(i), iteration == 0, refine));
            DeviceMemoryBarrierWithGroupSync();
            colour = next;
        }
        if (iteration < inputs.iterations) continue;
        laneChange[lane] = change;
        GroupMemoryBarrierWithGroupSync();
        float most = 0.;
        for (uint other = 0; other < 64; ++other) most = max(most, laneChange[other]);
        GroupMemoryBarrierWithGroupSync();
        if (most <= inputs.tolerance) break;
    }
}
