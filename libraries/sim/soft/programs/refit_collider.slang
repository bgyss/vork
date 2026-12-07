struct Inputs { Geometry collider; float3 origin; float3 originResidual; };
void compute(ComputeContext ctx, Inputs inputs) {
    uint lane = ctx.id.x;
    uint faces = geometry_triangle_count(inputs.collider);
    for (uint v=lane; v<geometry_vertex_count(inputs.collider); v+=64) {
        float3 translation=geometry_relative_translation(inputs.collider,inputs.origin,inputs.originResidual);
        float3 local=geometry_POSITION_load(inputs.collider,v);
        collider_position_store(v,translation+geometry_direction_to_world(inputs.collider,local));
    }
    DeviceMemoryBarrierWithGroupSync();
    if (faces <= 8u) return;
    // Contiguous face ranges retain source order, including equal-distance ties.
    uint chunk = (faces-1)/64+1;
    uint begin = lane*chunk;
    float3 lo = float3(3.402823e38), hi = -lo;
    for (uint f = begin; f < min(faces,begin+chunk); ++f) {
        uint3 ids=geometry_triangle_load(inputs.collider,f);
        for (uint k=0;k<3;++k) {
            float3 p=collider_position_load(ids[k]), previous=previous_collider_position_load(ids[k]);
            lo=min(lo,min(p,previous)); hi=max(hi,max(p,previous));
        }
    }
    collider_lo_store(64+lane,lo); collider_hi_store(64+lane,hi);
    DeviceMemoryBarrierWithGroupSync();
    for (uint level=32;level>0;level>>=1) {
        if (lane<level) {
            uint i=level+lane;
            collider_lo_store(i,min(collider_lo_load(2*i),collider_lo_load(2*i+1)));
            collider_hi_store(i,max(collider_hi_load(2*i),collider_hi_load(2*i+1)));
        }
        DeviceMemoryBarrierWithGroupSync();
    }
}
