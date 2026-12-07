bool contact_displacements(float4 plane,float4 end,float3 motion,float3 x,float3 old,float3 split,
        float staticFriction,float dynamicFriction,out float3 correction,out float3 positional) {
    correction=0;
    positional=0;
    float3 normal=plane.xyz;
    if (all(normal==0)) return false;
    float push=max(0.0,plane.w-dot(x,normal));
    if (push==0 && (all(end.xyz==0) || dot(end.xyz,x)>=end.w)) return false;
    float3 travel=x-old-motion;
    float3 tangent=travel-normal*dot(travel,normal);
    float l=length(tangent);
    float slip=l<=staticFriction*push?1.0:min(1.0,dynamicFriction*push/max(l,1.e-30));
    correction=push*normal-slip*tangent;
    float3 physical=travel-split;
    float impulse=max(0.0,-dot(physical,normal));
    float3 slide=physical-normal*dot(physical,normal);
    float speed=length(slide);
    float friction=speed<=staticFriction*impulse?1.0:min(1.0,dynamicFriction*impulse/max(speed,1.e-30));
    float3 response=impulse*normal-friction*slide;
    if(any(end.xyz!=0)) {
        correction+=max(0.0,end.w-dot(x+correction,end.xyz))*end.xyz;
        response+=max(0.0,-dot(physical+response,end.xyz))*end.xyz;
    }
    positional=correction-response;
    return true;
}

#ifndef SOFT_FEATURE_ROW
bool soft_contact_displacements(uint i,float3 x,float3 old,float3 split,
        float staticFriction,float dynamicFriction,out float3 correction,out float3 positional) {
    return contact_displacements(collider_plane_load(i),collider_end_plane_load(i),collider_motion_load(i),
        x,old,split,staticFriction,dynamicFriction,correction,positional);
}
#ifndef SOFT_CONTACT_PATCH
// The cooked surface uses one node of unit shape weight per contact sample.
void soft_solve_contact(uint i,float staticFriction,float dynamicFriction) {
    float3 x=p_load(i), split=split_shift_load(i);
    float3 correction,positional;
    if(soft_contact_displacements(i,x,old_load(i),split,staticFriction,dynamicFriction,
                                  correction,positional)) {
        p_store(i,x+correction);
        split_shift_store(i,split+positional);
    }
}
#endif
#endif
