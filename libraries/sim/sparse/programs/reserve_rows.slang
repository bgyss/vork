// Exclusive offsets into the packed columns. One group owns the scan;
// each lane sums a contiguous range so the layout follows input order.
struct Inputs {};
uint add_rows(uint a,uint b) {return a+min(b,0xffffffffu-a); }
groupshared uint sums[64];
void compute(ComputeContext ctx, Inputs inputs) {
    uint lane=ctx.id.x;
    uint span=(counts_count+63)/64;
    uint begin=min(lane*span,counts_count);
    uint end=min(begin+span,counts_count);
    uint total=0;
    for(uint i=begin;i<end;i++) total=add_rows(total,counts_load(i));
    sums[lane]=total;
    GroupMemoryBarrierWithGroupSync();
    for(uint stride=1;stride<64;stride*=2) {
        uint left=lane>=stride?sums[lane-stride]:0;
        GroupMemoryBarrierWithGroupSync();
        sums[lane]=add_rows(sums[lane],left);
        GroupMemoryBarrierWithGroupSync();
    }
    uint offset=lane==0?0:sums[lane-1];
    for(uint i=begin;i<end;i++) {
        offsets_store(i,offset);
        offset=add_rows(offset,counts_load(i));
    }
    if(lane==63) required_store(0,offset);
}
