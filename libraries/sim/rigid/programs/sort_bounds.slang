// Bitonic sort of the padded body IDs by swept-box centre: x, then z, then
// y, then ID. That is a strict total order, so the sorted heap is unique
// whichever passes produce it. A local pass (stride 0) sorts a block of
// keys in workgroup storage: from scratch when run is 0, otherwise the
// strides narrower than a block of one run wider than a block. A global
// pass runs one compare-exchange stride of at least a block. The builder
// schedules the passes for the heap it derives; each lane owns its pair.
struct Inputs { uint body_count; uint run; uint stride; };

static const uint BLOCK = 1024;
// Four 1,024-word arrays fit the portable 16 KiB workgroup storage budget.
groupshared uint ids[BLOCK];
groupshared float keyX[BLOCK];
groupshared float keyZ[BLOCK];
groupshared float keyY[BLOCK];

// The heap is derived, never authored: the least power of two holding every
// body. Zero when it does not fit the bound storage. The same function is in
// sort_bounds, build_bounds and query_pairs; the builder's tests compare them.
uint heapLeaves(uint bodies, uint capacity) {
    uint leaves = bodies <= 1 ? 1 : 2u << uint(firstbithigh(bodies - 1));
    return leaves != 0 && leaves <= capacity ? leaves : 0;
}

float3 centre(uint id) {
    if (id == 0xffffffff) return float3(0);
    return 0.5 * swept_min_load(id) + 0.5 * swept_max_load(id);
}

bool precedes(uint a, float3 ca, uint b, float3 cb) {
    if (a == 0xffffffff || b == 0xffffffff) return a < b;
    if (ca.x != cb.x) return ca.x < cb.x;
    if (ca.z != cb.z) return ca.z < cb.z;
    if (ca.y != cb.y) return ca.y < cb.y;
    return a < b;
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    // The query reports a heap that does not fit; sorting it would be wasted.
    uint leaves = heapLeaves(inputs.body_count, sorted_count);
    if (leaves == 0) return;
    if (inputs.stride != 0) {
        uint pair = ctx.id.x;
        if (pair >= leaves / 2) return;
        uint lower = 2 * pair - (pair % inputs.stride), upper = lower + inputs.stride;
        uint a = sorted_load(lower), b = sorted_load(upper);
        bool ascending = (lower & inputs.run) == 0;
        if (precedes(b, centre(b), a, centre(a)) == ascending) {
            sorted_store(lower, b);
            sorted_store(upper, a);
        }
        return;
    }
    uint lane = ctx.id.x % 64;
    uint size = min(leaves, BLOCK);
    uint first = ctx.id.x / 64 * size;
    if (first >= leaves) return;
    for (uint i = lane; i < size; i += 64) {
        uint id = inputs.run != 0 ? sorted_load(first + i)
                : first + i < inputs.body_count ? first + i : 0xffffffff;
        float3 c = centre(id);
        ids[i] = id;
        keyX[i] = c.x;
        keyZ[i] = c.z;
        keyY[i] = c.y;
    }
    GroupMemoryBarrierWithGroupSync();
    // Stop before the doubling wraps, whatever the heap size.
    uint last = inputs.run != 0 ? inputs.run : size;
    for (uint run = inputs.run != 0 ? inputs.run : 2; run != 0 && run <= last; run <<= 1) {
        for (uint stride = min(run, size) / 2; stride > 0; stride /= 2) {
            for (uint pair = lane; pair < size / 2; pair += 64) {
                uint lower = 2 * pair - (pair % stride), upper = lower + stride;
                uint a = ids[lower], b = ids[upper];
                float3 ca = float3(keyX[lower], keyY[lower], keyZ[lower]);
                float3 cb = float3(keyX[upper], keyY[upper], keyZ[upper]);
                bool ascending = ((first + lower) & run) == 0;
                if (precedes(b, cb, a, ca) == ascending) {
                    ids[lower] = b; keyX[lower] = cb.x; keyY[lower] = cb.y; keyZ[lower] = cb.z;
                    ids[upper] = a; keyX[upper] = ca.x; keyY[upper] = ca.y; keyZ[upper] = ca.z;
                }
            }
            GroupMemoryBarrierWithGroupSync();
        }
    }
    for (uint i = lane; i < size; i += 64) sorted_store(first + i, ids[i]);
}
