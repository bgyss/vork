// Each contact proposes one free colour. Each writable endpoint votes for
// the lowest canonical pair in that colour. Two votes make a matching edge.
struct Inputs { uint phase; uint round_index; uint lanes; uint pair_capacity; uint min_rows; uint body_count; };
static const uint palette = 32;
static const uint pending = 0x80000000;
static const uint empty = 0xffffffff;

uint priorityHash(uint value) {
    value ^= value >> 16;
    value *= 0x7feb352du;
    return value ^ (value >> 15);
}

groupshared uint remainingRows[64];
groupshared uint usedByTail;

// A high-degree body may exhaust the device-wide palette. Recolour the
// remaining edges in canonical order and pack disjoint edges together so a
// workgroup can process a whole overflow colour concurrently.
void packOverflow(uint first, uint count) {
    uint batch = 1, colours = 0;
    for (uint i = 0; i < count; ++i) {
        uint pair = colour_end_load(first+i);
        uint a = pair_a_load(pair), b = pair_b_load(pair);
        bool wa = inverse_mass_load(a)>0, wb = inverse_mass_load(b)>0;
        uint ma = wa && batch_load(a)==batch ? mask_load(a) : 0;
        uint mb = wb && batch_load(b)==batch ? mask_load(b) : 0;
        uint c = chooseColour(batch,ma,mb) - 32;
        if (wa) { mask_store(a,ma); batch_store(a,batch); }
        if (wb) { mask_store(b,mb); batch_store(b,batch); }
        colour_store(pair,palette+c);
        while (colours<=c) colour_sizes_store(first+colours++,0);
        colour_sizes_store(first+c,colour_sizes_load(first+c)+1);
    }
    uint offset=first;
    for (uint c=0; c<colours; ++c) {
        colour_offsets_store(first+c,offset);
        offset+=colour_sizes_load(first+c);
    }
    for (uint i=0; i<count; ++i) {
        uint pair=colour_end_load(first+i), c=first+colour_load(pair)-palette;
        uint dest=colour_offsets_load(c);
        island_pairs_store(dest,pair);
        colour_offsets_store(c,dest+1);
    }
    colour_count_atomic_max(0,palette+colours);
}

// Compact unresolved votes in pair order. Each lane owns one contiguous
// slice. A prefix across the 64 slice counts preserves the original order.
void finishColouring(uint root, uint lane, uint minRows) {
    uint size = island_size_load(root);
    if (size <= minRows) return;
    uint first = island_first_load(root);
    uint span = (size + 63) / 64;
    uint begin = min(lane * span,size), end = min(begin + span,size);
    uint n = 0;
    for (uint i = begin; i < end; ++i)
        if (colour_load(colour_pairs_load(first+i)) == empty) ++n;
    remainingRows[lane] = n;
    GroupMemoryBarrierWithGroupSync();
    uint offset = 0;
    for (uint j = 0; j < lane; ++j) offset += remainingRows[j];
    for (uint i = begin; i < end; ++i) {
        uint pair = colour_pairs_load(first+i);
        if (colour_load(pair) == empty) island_pairs_store(first+offset++,pair);
    }
    AllMemoryBarrierWithGroupSync();
    if (lane == 0) {
        n = 0;
        for (uint j = 0; j < 64; ++j) n += remainingRows[j];
        uint residual = 0, used = 0;
        for (uint j = 0; j < n; ++j) {
            uint pair = island_pairs_load(first+j);
            uint a = pair_a_load(pair), b = pair_b_load(pair);
            bool wa = inverse_mass_load(a)>0, wb = inverse_mass_load(b)>0;
            uint ma = wa ? mask_load(a) : 0, mb = wb ? mask_load(b) : 0;
            uint free = ~(ma | mb);
            if (free == 0) {
                colour_end_store(first+residual++,pair);
            } else {
                uint c = firstbitlow(free), bit = 1u << c;
                if (wa) mask_store(a,ma | bit);
                if (wb) mask_store(b,mb | bit);
                colour_store(pair,c);
                used |= bit;
            }
        }
        if (residual != 0) {
            packOverflow(first,residual);
            dense_counts_atomic_max(palette,1);
        }
        colour_end_store(first,residual);
        usedByTail = used;
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane < palette && (usedByTail & (1u << lane)) != 0) {
        dense_counts_atomic_max(lane,1);
        colour_count_atomic_max(0,lane+1);
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    uint i = ctx.id.x;
    uint count = required_load(0);
    if (remaining_load(0) <= 0. || count > inputs.pair_capacity || graph_cache_load(0) != 0) return;
    if (inputs.phase == 0 || inputs.phase == 4) {
        colour_claims_store(i,empty);
        if (inputs.phase == 0 && inputs.round_index == 0 && i <= palette) dense_counts_store(i,0);
        return;
    }
    if (inputs.phase == 3) {
        finishColouring(i/64,i%64,inputs.min_rows);
        return;
    }
    for (uint pair = i; pair < count; pair += inputs.lanes) {
        if (contact_count_load(pair) == 0) continue;
        uint a = pair_a_load(pair), b = pair_b_load(pair);
        bool wa = inverse_mass_load(a) > 0, wb = inverse_mass_load(b) > 0;
        uint root = parent_load(wa ? a : b);
        if (island_size_load(root) <= inputs.min_rows) continue;
        uint c = colour_load(pair);
        if (inputs.phase == 5) {
            // Each matching edge has a distinct writable owner. Reuse the
            // vote storage in colour-major order for coalesced solve reads.
            if (c < palette) {
                uint owner = wa ? a : b;
                colour_claims_store(c * inputs.body_count + owner, pair);
            }
        } else if (inputs.phase == 1) {
            if (inputs.round_index != 0 && c != empty) continue;
            uint used = (wa ? mask_load(a) : 0) | (wb ? mask_load(b) : 0);
            uint available = ~used;
            if (available == 0) { colour_store(pair,empty); continue; }
            uint start = priorityHash(pair+inputs.round_index) % palette;
            uint tail = available & (0xffffffffu << start);
            c = firstbitlow(tail != 0 ? tail : available);
            colour_store(pair,pending | c);
            if (wa) colour_claims_atomic_min(a*palette+c,pair);
            if (wb) colour_claims_atomic_min(b*palette+c,pair);
        } else if (c != empty && (c & pending) != 0) {
            c &= ~pending;
            if ((wa && colour_claims_load(a*palette+c) != pair) ||
                (wb && colour_claims_load(b*palette+c) != pair)) { colour_store(pair,empty); continue; }
            if (wa) mask_atomic_or(a,1u << c);
            if (wb) mask_atomic_or(b,1u << c);
            colour_store(pair,c);
            dense_counts_atomic_add(c,1);
            colour_count_atomic_max(0,c+1);
        }
    }
}
