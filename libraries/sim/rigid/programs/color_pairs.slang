// Independent dynamic islands can choose their colours concurrently. Within
// each island process contacts in pair-ID order, including overflow batches.
struct Inputs { uint body_count; uint pair_capacity; uint lanes; uint active; uint colour_roots; };
groupshared uint blockSizes[64];
groupshared uint roots[64];
groupshared uint positions[64];

void colourIsland(uint first, uint size) {
    uint batch = 0, colours = 0;
    for (uint i = first; i < first + size; ++i) {
        uint pair = colour_pairs_load(i);
        uint a = pair_a_load(pair), b = pair_b_load(pair);
        bool activeA = inverse_mass_load(a) > 0, activeB = inverse_mass_load(b) > 0;
        uint usedA = activeA && batch_load(a) == batch ? mask_load(a) : 0;
        uint usedB = activeB && batch_load(b) == batch ? mask_load(b) : 0;
        uint c = chooseColour(batch, usedA, usedB);
        colour_store(pair, c);
        while (colours <= c) colour_sizes_store(first + colours++, 0);
        colour_sizes_store(first + c, colour_sizes_load(first + c) + 1);
        if (activeA) { mask_store(a, usedA); batch_store(a, batch); }
        if (activeB) { mask_store(b, usedB); batch_store(b, batch); }
    }
    colour_count_atomic_max(0, colours);
    uint offset = first;
    for (uint c = 0; c < colours; ++c) {
        uint n = colour_sizes_load(first + c);
        colour_offsets_store(first + c, offset);
        if (n > 0) colour_end_store(offset, offset + n);
        offset += n;
    }
    for (uint i = first; i < first + size; ++i) {
        uint pair = colour_pairs_load(i), c = first + colour_load(pair);
        uint index = colour_offsets_load(c);
        island_pairs_store(index, pair);
        colour_offsets_store(c, index + 1);
    }
}

// A workgroup owns a component's conflict masks and disjoint output slice.
// Keep the ordered greedy walk in workgroup memory when the component fits.
// Larger components take the identical colour rule with their arena columns.
static const uint residentRows = 256;
groupshared uint2 endpoints[residentRows];
groupshared uint2 masks[residentRows];
groupshared uint histogram[residentRows], cursor[residentRows];
groupshared uint coloursForPair[residentRows], order[residentRows];
groupshared uint usedColours;

void colourRoot(uint root, uint lane) {
    uint count = island_size_load(root);
    if (count == 0) return;
    uint first = island_first_load(root), members = member_size_load(root);
    if (count > residentRows || members > residentRows) {
        if (lane == 0) colourIsland(first,count);
        return;
    }
    for (uint i=lane; i<members; i+=64) masks[i]=uint2(0);
    for (uint i=lane; i<count; i+=64) {
        uint pair = colour_pairs_load(first+i);
        uint a = pair_a_load(pair), b = pair_b_load(pair);
        endpoints[i]=uint2(inverse_mass_load(a)>0. ? member_index_load(a) : residentRows,
                           inverse_mass_load(b)>0. ? member_index_load(b) : residentRows);
        histogram[i]=0;
    }
    GroupMemoryBarrierWithGroupSync();
    if (lane==0) {
        uint batch=0, colours=0;
        for (uint i=0; i<count; ++i) {
            uint2 ids=endpoints[i];
            uint a=ids.x, b=ids.y;
            uint usedA=0, usedB=0;
            if (a<residentRows) { uint2 previous=masks[a]; if (previous.y==batch) usedA=previous.x; }
            if (b<residentRows) { uint2 previous=masks[b]; if (previous.y==batch) usedB=previous.x; }
            uint c=chooseColour(batch,usedA,usedB);
            if (a<residentRows) masks[a]=uint2(usedA,batch);
            if (b<residentRows) masks[b]=uint2(usedB,batch);
            coloursForPair[i]=c;
            histogram[c]++;
            colours=max(colours,c+1);
        }
        uint offset=first;
        for (uint c=0; c<colours; ++c) {
            cursor[c]=offset;
            offset+=histogram[c];
        }
        for (uint i=0; i<count; ++i) order[i]=cursor[coloursForPair[i]]++;
        usedColours=colours;
        colour_count_atomic_max(0,colours);
    }
    GroupMemoryBarrierWithGroupSync();
    for (uint i=lane; i<count; i+=64) {
        uint pair=colour_pairs_load(first+i);
        colour_store(pair,coloursForPair[i]);
        island_pairs_store(order[i],pair);
    }
    for (uint i=lane; i<members; i+=64) {
        uint body=member_rows_load(member_first_load(root)+i);
        mask_store(body,masks[i].x);
        batch_store(body,masks[i].y);
    }
    for (uint c=lane; c<usedColours; c+=64) {
        uint n=histogram[c], end=cursor[c];
        colour_sizes_store(first+c,n);
        colour_offsets_store(first+c,end);
        if (n!=0) colour_end_store(end-n,end);
    }
}

void partition(uint count, uint first, uint end, uint lane, uint lanes, bool members) {
    uint total = 0;
    for (uint id = first; id < end; ++id) total += members ? member_size_load(id) : island_size_load(id);
    blockSizes[lane] = total;
    if (lanes > 1) GroupMemoryBarrierWithGroupSync();
    uint offset = 0;
    for (uint i = 0; i < lane; ++i) offset += blockSizes[i];
    for (uint id = first; id < end; ++id) {
        if (members) {
            member_first_store(id,offset);
            offset += member_size_load(id);
            member_size_store(id,0);
        } else {
            island_first_store(id,offset);
            offset += island_size_load(id);
            island_size_store(id,0);
        }
    }
    if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
    // Stable partition. Each island then owns its entire slice, including
    // colour histograms, output rows and all dynamic-body conflict masks.
    for (uint tile = 0; tile < count; tile += lanes) {
        uint pair = tile + lane;
        uint root = 0xffffffff;
        if (pair < count) root = members ? parent_load(pair) : colour_load(pair);
        roots[lane] = root;
        if (lanes > 1) GroupMemoryBarrierWithGroupSync();
        uint leader = lane, rank = 0;
        if (root != 0xffffffff) {
            for (uint i = 0; i < lane; ++i) {
                if (roots[i] == root) {
                    leader = min(leader, i);
                    ++rank;
                }
            }
            if (leader == lane) {
                uint size = 1;
                for (uint i = lane + 1; i < lanes; ++i)
                    if (roots[i] == root) ++size;
                if (members) {
                    uint n = member_size_load(root);
                    positions[lane] = member_first_load(root)+n;
                    member_size_store(root,n+size);
                } else {
                    uint n = island_size_load(root);
                    positions[lane] = island_first_load(root)+n;
                    island_size_store(root,n+size);
                }
            }
        }
        if (lanes > 1) GroupMemoryBarrierWithGroupSync();
        if (root != 0xffffffff) {
            uint row = positions[leader]+rank;
            if (members) {
                member_rows_store(row,pair);
                member_index_store(pair,row-member_first_load(root));
            } else colour_pairs_store(row,pair);
        }
        if (lanes > 1) AllMemoryBarrierWithGroupSync();
    }
}

void compute(ComputeContext ctx, Inputs inputs) {
    if (remaining_load(0) <= 0. || graph_cache_load(0) != 0) return;
    uint count = required_load(0);
    if (count > inputs.pair_capacity) return;
    if (inputs.colour_roots != 0) {
        if (inputs.colour_roots > 1 && island_size_load(ctx.id.x/64) > inputs.colour_roots) return;
        colourRoot(ctx.id.x/64, ctx.id.x%64);
        return;
    }
    uint lane = ctx.id.x, lanes = max(1u, inputs.lanes);
    uint block = (inputs.body_count + lanes - 1) / lanes;
    uint first = min(lane * block, inputs.body_count);
    uint end = min(first + block, inputs.body_count);
    for (uint id = first; id < end; ++id) {
        island_size_store(id, 0);
        member_size_store(id,0);
        mask_store(id, 0);
        batch_store(id, 0);
    }
    if (lane == 0) colour_count_store(0, 0);
    if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
    for (uint id = lane; id < inputs.active; id += lanes) member_size_atomic_add(parent_load(id),1);
    for (uint pair = lane; pair < count; pair += lanes) {
        uint root = 0xffffffff;
        if (contact_count_load(pair) != 0) {
            uint body = pair_a_load(pair);
            if (inverse_mass_load(body) == 0) body = pair_b_load(pair);
            root = parent_load(body);
            island_size_atomic_add(root, 1);
        }
        colour_store(pair, root);
    }
    if (lanes > 1) DeviceMemoryBarrierWithGroupSync();
    partition(count,first,end,lane,lanes,false);
    partition(inputs.active,first,end,lane,lanes,true);
    if (lane == 0) graph_cache_store(1,1);
}
