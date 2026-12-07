// Heap indices start at one. Empty padding has inverted bounds and cannot overlap.
// A subtree pass (top 0) refits each workgroup's own subtree of `subtree`
// leaves in workgroup storage, from its leaves up to its root. The top pass
// (top 1, one workgroup) refits the levels above those roots.
struct Inputs { uint body_count; uint subtree; uint top; };

static const uint SPAN = 256;
groupshared float3 lowerBound[SPAN];
groupshared float3 upperBound[SPAN];

// The heap is derived, never authored: the least power of two holding every
// body. Zero when it does not fit the bound storage. The same function is in
// sort_bounds, build_bounds and query_pairs; the builder's tests compare them.
uint heapLeaves(uint bodies, uint capacity) {
    uint leaves = bodies <= 1 ? 1 : 2u << uint(firstbithigh(bodies - 1));
    return leaves != 0 && leaves <= capacity ? leaves : 0;
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint leaves = heapLeaves(inputs.body_count, min(sorted_count, min(tree_min_count, tree_max_count) / 2));
    uint span = min(min(inputs.subtree, SPAN), leaves);
    if (span == 0) return;
    uint roots = leaves / span;
    uint lane = ctx.id.x % 64;
    if (inputs.top != 0) {
        if (ctx.id.x >= 64) return;
        for (uint level = roots / 2; level > 0; level /= 2) {
            for (uint slot = lane; slot < level; slot += 64) {
                uint node = level + slot;
                tree_min_store(node, min(tree_min_load(2 * node), tree_min_load(2 * node + 1)));
                tree_max_store(node, max(tree_max_load(2 * node), tree_max_load(2 * node + 1)));
            }
            DeviceMemoryBarrierWithGroupSync();
        }
        return;
    }
    uint group = ctx.id.x / 64;
    if (group >= roots) return;
    for (uint slot = lane; slot < span; slot += 64) {
        uint body = sorted_load(group * span + slot);
        float3 lower = float3(3.4028234e38), upper = -lower;
        if (body != 0xffffffff) {
            lower = swept_min_load(body);
            upper = swept_max_load(body);
        }
        lowerBound[slot] = lower;
        upperBound[slot] = upper;
        tree_min_store(leaves + group * span + slot, lower);
        tree_max_store(leaves + group * span + slot, upper);
    }
    GroupMemoryBarrierWithGroupSync();
    // At width w this group owns nodes roots * w + group * w + [0, w).
    // Each lane refits at most two of a level's nodes: slot lane and lane + 64.
    for (uint width = span / 2; width > 0; width /= 2) {
        uint second = lane + 64;
        float3 lower0 = min(lowerBound[2 * lane], lowerBound[2 * lane + 1]);
        float3 upper0 = max(upperBound[2 * lane], upperBound[2 * lane + 1]);
        float3 lower1 = lower0, upper1 = upper0;
        if (second < width) {
            lower1 = min(lowerBound[2 * second], lowerBound[2 * second + 1]);
            upper1 = max(upperBound[2 * second], upperBound[2 * second + 1]);
        }
        GroupMemoryBarrierWithGroupSync();
        uint node = roots * width + group * width;
        if (lane < width) {
            lowerBound[lane] = lower0;
            upperBound[lane] = upper0;
            tree_min_store(node + lane, lower0);
            tree_max_store(node + lane, upper0);
        }
        if (second < width) {
            lowerBound[second] = lower1;
            upperBound[second] = upper1;
            tree_min_store(node + second, lower1);
            tree_max_store(node + second, upper1);
        }
        GroupMemoryBarrierWithGroupSync();
    }
}
