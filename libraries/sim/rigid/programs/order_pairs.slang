// Offsets already group pairs by their smaller ID. Sort each disjoint segment
// by the larger ID before assigning constraints to colors.
struct Inputs { uint capacity; };

void sift(uint base, uint root, uint size) {
    while (root < size / 2) {
        uint child = root * 2 + 1;
        uint largest = pair_b_load(base + child);
        if (child + 1 < size && pair_b_load(base + child + 1) > largest) {
            child++;
            largest = pair_b_load(base + child);
        }
        uint parent = pair_b_load(base + root);
        if (parent >= largest) return;
        pair_b_store(base + child, parent);
        pair_b_store(base + root, largest);
        root = child;
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (ccd_status_load(RIGID_FAIL_TICK) != 0xffffffff) {
        // A pass of this tick, the emit traversal included, recorded a
        // failure: its pairs may be partial. Stop every pair reader and
        // the clock before they consume them.
        if (ctx.id.x == 0) remaining_store(0, 0.);
        return;
    }
    if (remaining_load(0) <= 0.) return;
    if (required_load(0) > inputs.capacity) return;
    uint size = counts_load(ctx.id.x);
    uint base = offsets_load(ctx.id.x);
    for (uint i = size / 2; i > 0; i--) sift(base, i - 1, size);
    while (size > 1) {
        size--;
        uint largest = pair_b_load(base);
        pair_b_store(base, pair_b_load(base + size));
        pair_b_store(base + size, largest);
        sift(base, 0, size);
    }
}
