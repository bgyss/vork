struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    if(step_fraction_load(0)==0) return;
    uint i=ctx.id.x;
    float3 shift=0,split=0;
    float count=0;
    for(uint j=corner_offsets_load(i);j<corner_offsets_load(i+1);++j) {
        uint corner=contact_corners_load(j);
        if(active_contact_count_load(corner/4)==0) continue;
        float4 proposal=patch_shift_load(corner);
        if(proposal.w==0) continue;
        shift+=proposal.xyz;
        split+=patch_split_load(corner);
        count+=proposal.w;
    }
    if(count>0) {
        uint node=contact_node_load(i);
        p_store(node,p_load(node)+shift/count);
        split_shift_store(node,split_shift_load(node)+split/count);
    }
}
