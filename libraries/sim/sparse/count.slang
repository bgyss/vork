// One workgroup scans 256 coarse cells in coordinate order. Each lane owns
// four consecutive keys and publishes their ranks after the group prefix.
struct Inputs {};
groupshared uint partial[64];
void compute(ComputeContext ctx, Inputs inputs) {
    uint block = ctx.id.x >> 6;
    uint lane = ctx.id.x & 63u;
    uint first = block * 256u + 4u * lane;
    uint mask = 0;
    for (uint j = 0; j < 4; ++j) {
        if (first+j < support_count && support_load(first+j) != 0u) mask |= 1u << j;
    }
    uint live = countbits(mask);
    partial[lane] = live;
    GroupMemoryBarrierWithGroupSync();
    for (uint stride = 1; stride < 64; stride <<= 1) {
        uint left = lane >= stride ? partial[lane-stride] : 0u;
        GroupMemoryBarrierWithGroupSync();
        partial[lane] += left;
        GroupMemoryBarrierWithGroupSync();
    }
    uint rank = partial[lane] - live;
    for (uint j = 0; j < 4 && first+j < support_count; ++j) {
        bool present = (mask & (1u << j)) != 0;
        page_store(first+j, present ? rank : 0xffffffffu);
        rank += uint(present);
    }
    if (lane == 63u) blocks_store(block,partial[lane]);
}
