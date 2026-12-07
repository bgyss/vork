struct Inputs {};
void compute(ComputeContext tick, Inputs i) {
    uint id=tick.id.x;
    uint3 node=nodes_load(id);
    float3 lo=asfloat(0x7f800000u), hi=-lo;
    for(uint k=node.x;k<node.x+node.y;++k) {
        uint3 tri=triangles_load(order_load(k));
        float3 a=end_load(tri.x), b=end_load(tri.y), c=end_load(tri.z);
        lo=min(lo,min(a,min(b,c)));
        hi=max(hi,max(a,max(b,c)));
    }
    lower_store(id,lo);
    upper_store(id,hi);
}
