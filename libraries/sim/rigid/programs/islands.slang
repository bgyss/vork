// Possible swept interactions connect dynamic bodies. The minimum body ID is the representative,
// independent of which lane links the components first.
struct Inputs {
    uint body_count; uint pair_capacity; uint rest_ticks;
    float linear_limit; float angular_limit;
    uint count_rest; // 0 wakes, 1 counts rest, 2 checks rest; 3 and 4 reuse the wake graph
    uint lanes;
};

groupshared uint membershipMismatch[64];

uint rootOf(uint body) {
    uint parent = parent_load(body);
    while (parent != body) {
        body = parent;
        parent = parent_load(body);
    }
    return body;
}

void connect(uint a, uint b) {
    while (true) {
        a = rootOf(a);
        b = rootOf(b);
        if (a == b) return;
        uint hi = max(a,b), lo = min(a,b);
        uint previous = parent_atomic_compare_exchange(hi, hi, lo);
        if (previous == hi) return;
        a = previous;
        b = lo;
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0.) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    uint lane = ctx.id.x, lanes = max(1u, inputs.lanes);
    uint operation = inputs.count_rest >= 3 ? inputs.count_rest - 2 : inputs.count_rest;

    bool firstIncoming = operation == 0 && work_counts_load(RIGID_SWEEPS) == 0;
    // Connections may disappear from the swept row set after an impact.
    // Keep their labels until this tick ends. Reconstruct from current
    // swept rows at the next tick, including the cached-colour fast path.

    for (uint id = lane; id < inputs.body_count; id += lanes) {
        if (firstIncoming) parent_store(id, id);
        island_rest_store(id, inputs.rest_ticks);
        island_support_store(id, 0);
    }
    if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
    if (firstIncoming) {
        for (uint pair = lane; pair < count; pair += lanes) {
            uint a = pair_a_load(pair), b = pair_b_load(pair);
            if (inverse_mass_load(a) > 0 && inverse_mass_load(b) > 0) {
                connect(a,b);
            }
        }
        if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
        bool reuse = graph_cache_load(0) != 0;
        uint mismatch = 0;
        for (uint id = lane; id < inputs.body_count; id += lanes) {
            uint root = rootOf(id);
            parent_store(id, root);
            // wake_changes already verified all pair IDs and constraint
            // presence. Retain colouring only if each writable body also
            // occupies its previous slot under its newly computed root.
            if (reuse && inverse_mass_load(id) > 0.) {
                uint index = member_index_load(id);
                if (index >= member_size_load(root)) mismatch = 1;
                else if (member_rows_load(member_first_load(root)+index) != id) mismatch = 1;
            }
        }
        membershipMismatch[lane] = mismatch;
        if (lanes > 1) AllMemoryBarrierWithGroupSync();
        if (reuse && lane == 0) {
            for (uint i=0; i<lanes; ++i) mismatch |= membershipMismatch[i];
            if (mismatch != 0) graph_cache_store(0,0);
        }
    }
    for (uint pair = lane; pair < count; pair += lanes) {
        if (contact_count_load(pair) == 0) continue;
        uint a = pair_a_load(pair), b = pair_b_load(pair);
        if (speculative_load(pair) != 0) continue;
        bool fixedA = inverse_mass_load(a) == 0, fixedB = inverse_mass_load(b) == 0;
        if (fixedA == fixedB) continue;
        uint root = parent_load(fixedA ? b : a);
        island_support_atomic_max(root, 1);
        if (changed_load(fixedA ? a : b) != 0) island_rest_atomic_min(root, 0);
    }
    for (uint id = lane; id < inputs.body_count; id += lanes) {
        if (inverse_mass_load(id) == 0 || local_active_load(id)==0) continue;
        uint ticks = rest_load(id);
        bool moving = length(velocity_load(id)) > inputs.linear_limit
                   || length(angular_velocity_load(id)) > inputs.angular_limit;
        if (changed_load(id) != 0 || (operation != 0 && moving)) ticks = 0;
        else if (operation == 1 && local_sweeps_load(parent_load(id))==0 && ticks < inputs.rest_ticks) ++ticks;
        island_rest_atomic_min(parent_load(id), ticks);
    }
    if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
    for (uint id = lane; id < inputs.body_count; id += lanes) {
        if (inverse_mass_load(id) == 0 || local_active_load(id)==0) continue;
        uint root = parent_load(id);
        uint ticks = island_support_load(root) != 0 ? island_rest_load(root) : 0;
        bool sleep = inputs.rest_ticks > 0 && ticks >= inputs.rest_ticks;
        rest_store(id, ticks);
        asleep_store(id, sleep ? 1 : 0);
        if (sleep) {
            velocity_store(id, float3(0));
            angular_velocity_store(id, float3(0));
        }
    }
}
