struct Inputs {};
void compute(ComputeContext tick, Inputs i) {
    uint id=tick.id.x;
    uint3 node=nodes_load(id);
    if(node.z!=id+1u) return;
    float3 lo=asfloat(0x7f800000u), hi=-lo;
    for(uint k=node.x;k<node.x+node.y;++k) {
        uint3 tri=triangles_load(order_load(k));
        for(uint v=0;v<3;++v) {
            float3 left=start_load(tri[v]), right=incoming_load(tri[v]), post=end_load(tri[v]);
            lo=min(lo,min(left,min(right,post)));
            hi=max(hi,max(left,max(right,post)));
        }
    }
    lower_store(id,lo);
    upper_store(id,hi);
}
