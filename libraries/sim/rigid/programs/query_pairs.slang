// One traversal per body, in increasing child order. Run once to count,
// then again after the exclusive scan to fill disjoint segments.
struct Inputs { uint body_count; uint emit_pairs; uint mesh_count; };

// The heap is derived, never authored: the least power of two holding every
// body. Zero when it does not fit the bound storage. The same function is in
// sort_bounds, build_bounds and query_pairs; the builder's tests compare them.
uint heapLeaves(uint bodies, uint capacity) {
    uint leaves = bodies <= 1 ? 1 : 2u << uint(firstbithigh(bodies - 1));
    return leaves != 0 && leaves <= capacity ? leaves : 0;
}

// CCD receipt fields and numeric failure codes, shared with compute_sim_status.rs.
static const uint invalid_bvh = 5;

float3 toLocal(float4 q, float3 v) {
    float3 t = 2 * cross(-q.xyz, v);
    return v + q.w*t + cross(-q.xyz, t);
}

// Intersect the three time intervals over which the angularly padded
// leaf boxes can meet. Overlap on each axis at a different instant does
// not connect two trajectories. A surviving interval still needs contact
// generation and an outgoing certificate after the solve.
bool overlapsInTime(uint a, uint b, float3 lowerA, float3 upperA, float interval) {
    float3 travelA = tick_velocity_load(a) * interval;
    float3 travelB = tick_velocity_load(b) * interval;
    float3 lowerB = swept_min_load(b), upperB = swept_max_load(b);
    float3 lower = (lowerA - min(travelA, 0.)) - (upperB - max(travelB, 0.));
    float3 upper = (upperA - max(travelA, 0.)) - (lowerB - min(travelB, 0.));
    float3 relative = travelB - travelA;
    float3 magnitude = max(abs(lowerA), abs(upperA)) + max(abs(lowerB), abs(upperB))
                     + abs(travelA) + abs(travelB);
    if (!all(isfinite(magnitude))) return true;
    // Allow for forming the swept leaves, undoing their translations,
    // subtracting their endpoints, and rounding the slab intersections.
    float3 pad = 16. * 1.1920929e-7 * max(magnitude, 1e-20);
    float first = 0., last = 1.;
    for (uint axis = 0; axis < 3; ++axis) {
        float lo = lower[axis] - pad[axis], hi = upper[axis] + pad[axis];
        float v = relative[axis];
        if (v == 0.) {
            if (lo > 0. || hi < 0.) return false;
        } else {
            float t0 = lo / v, t1 = hi / v;
            first = max(first, min(t0, t1));
            last = min(last, max(t0, t1));
        }
    }
    return first <= last;
}

void invalidBvh(ComputeContext ctx) {
    ccd_status_atomic_min(RIGID_FAIL_BODY, ctx.id.x);
    ccd_status_atomic_exchange(RIGID_FAIL_CODE, invalid_bvh);
    ccd_status_atomic_exchange(RIGID_FAIL_REQUIRED, 0);
    ccd_status_atomic_compare_exchange(RIGID_FAIL_TICK, 0xffffffff, ctx.frame);
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    // Admission checks the body count and storage; this bound keeps every
    // traversal finite even so.
    uint leaves = heapLeaves(inputs.body_count, min(sorted_count, min(tree_min_count, tree_max_count) / 2));
    if (leaves == 0) {
        invalidBvh(ctx);
        return;
    }
    uint body = ctx.id.x;
    if (body >= inputs.body_count) return;
    float3 lower = swept_min_load(body);
    float3 upper = swept_max_load(body);
    bool active = inverse_mass_load(body) > 0;
    uint offset = inputs.emit_pairs != 0 ? offsets_load(body) : 0;
    uint count = 0;
    uint node = 1;
    // This implicit binary tree has at most 2 * leaves - 1 visited nodes.
    for (uint visited = 0; visited < 2 * leaves - 1; ++visited) {
        bool overlaps = all(tree_min_load(node) <= upper) && all(tree_max_load(node) >= lower);
        if (overlaps) {
            if (node < leaves) {
                node *= 2;
                continue;
            }
            uint other = sorted_load(node - leaves);
            if (other != 0xffffffff && other > body && (active || inverse_mass_load(other) > 0)
                && overlapsInTime(body, other, lower, upper, ctx.dt)) {
                if (inputs.emit_pairs != 0) {
                    pair_a_store(offset + count, body);
                    pair_b_store(offset + count, other);
                }
                count++;
            }
        }
        // Skip this subtree. Ascend past right children to the next sibling.
        while ((node & 1) != 0) node >>= 1;
        if (node == 0) break;
        node++;
    }
    if (active) {
        uint meshCount = min(mesh_base_count, min(mesh_start_count, mesh_end_count));
        uint nodeCount = min(min(mesh_lower_count, mesh_upper_count), min(mesh_escape_count, mesh_leaf_count));
        if (inputs.mesh_count > meshCount) {
            invalidBvh(ctx);
            return;
        }
        for (uint mesh = 0; mesh < inputs.mesh_count; ++mesh) {
            uint base = mesh_base_load(mesh);
            float4 q = rotation_load(base);
            float3 centre = toLocal(q, (lower + upper)*0.5 - position_load(base));
            float3 halfSize = (upper-lower)*0.5;
            float3 extent = abs(toLocal(q,float3(halfSize.x,0,0)))
                          + abs(toLocal(q,float3(0,halfSize.y,0)))
                          + abs(toLocal(q,float3(0,0,halfSize.z)));
            uint i = mesh_start_load(mesh), end = mesh_end_load(mesh);
            if (i > end || end > nodeCount) {
                invalidBvh(ctx);
                return;
            }
            // The exclusive end is the legal escape from the root.
            uint nodeBudget = end - i;
            for (uint visited = 0; visited < nodeBudget && i < end; ++visited) {
                if (any(mesh_upper_load(i) < centre-extent) || any(mesh_lower_load(i) > centre+extent)) {
                    uint escape = mesh_escape_load(i);
                    if (escape <= i || escape > end) {
                        invalidBvh(ctx);
                        return;
                    }
                    i = escape;
                    continue;
                }
                uint leaf = mesh_leaf_load(i++);
                if (leaf == 0xffffffff) continue;
                if (inputs.emit_pairs != 0) {
                    pair_a_store(offset+count,body);
                    pair_b_store(offset+count,leaf);
                }
                ++count;
            }
        }
    }
    if (inputs.emit_pairs == 0) counts_store(body, count);
}
