#include "sim/soft/closest.slang"
float3 collider_at(uint vertex,float fraction) {
    return lerp(previous_collider_position_load(vertex),collider_position_load(vertex),fraction);
}
// A boundary point enters a collider face from its front.
bool soft_face_hit(float3 p0,float3 p1,float3 a0,float3 b0,float3 c0,
                   float3 a,float3 b,float3 c,out float time,out float3 weights,out float3 normal) {
    float side;
    return sim_face_crossing(p0,p1,a0,b0,c0,a,b,c,false,time,weights,normal,side);
}
void soft_contact(uint i,Inputs inputs) {
    uint4 ids=boundary_ids_load(i);
    float4 w=boundary_weights_load(i);
    float3 x=0,old=0;
    for(uint k=0;k<4;++k) {
        x+=w[k]*p_load(ids[k]);old+=w[k]*old_load(ids[k]);
    }
    float3 endNormal=0;
    int bestPriority=-1;
    float firstHit=2; float best=3.402823e38; float3 near=0,normal=0,motion=0;
    uint4 clock=step_clock_load(0);
    float start=float(clock.w-clock.x)/float(clock.w);
    float finish=start+step_fraction_load(0);
    uint faces=geometry_triangle_count(inputs.collider);
    uint chunk=faces==0?0:(faces-1)/64+1;
    float3 queryLo=min(x,old)-inputs.contactOffset,queryHi=max(x,old)+inputs.contactOffset;
    // Visit left children first to preserve face order when distances tie.
    uint node=1;
    while(node!=0){
        uint begin=0,end=faces;
        if(faces>8){
            bool overlap=all(queryLo<=collider_hi_load(node))&&all(collider_lo_load(node)<=queryHi);
            if(overlap && node<64){node*=2;continue;}
            begin=node>=64?(node-64)*chunk:0;
            end=overlap?min(faces,begin+chunk):begin;
            while((node&1)!=0)node>>=1;
            node=node==0?0:node+1;
        }else node=0;
        for(uint f=begin;f<end;++f){
            uint3 tri=geometry_triangle_load(inputs.collider,f);
            float3 a=collider_at(tri.x,finish);
            float3 b=collider_at(tri.y,finish);
            float3 c=collider_at(tri.z,finish);
            float3 a0=collider_at(tri.x,start),b0=collider_at(tri.y,start),c0=collider_at(tri.z,start);
            float t;
            float3 weights,faceNormal;
            if(soft_face_hit(old,x,a0,b0,c0,a,b,c,t,weights,faceNormal)) {
                if(t<firstHit) {
                    firstHit=t;
                    near=weights.x*a+weights.y*b+weights.z*c;
                    normal=faceNormal;
                    float3 endArea=cross(b-a,c-a);
                    endNormal=dot(endArea,endArea)>0?normalize(endArea):faceNormal;
                    motion=near-(weights.x*a0+weights.y*b0+weights.z*c0);
                }
                continue;
            }
            if(firstHit<=1) continue;
            float3 area=cross(b-a,c-a);
            if(dot(area,area)==0)continue;
            faceNormal=normalize(area);
            float3 q=cloth_closest(x,a,b,c,weights);
            float d=dot(x-q,x-q);
            if(d>inputs.contactOffset*inputs.contactOffset) continue;
            float3 startArea=cross(b0-a0,c0-a0);
            bool front=dot(old-a0,startArea)>=0;
            bool violated=dot(faceNormal,x-q)<inputs.restOffset;
            // A back face can point through a thin solid. Use it only as an overlap fallback.
            int priority=front?(violated?2:1):0;
            if(priority>bestPriority || (priority==bestPriority && d<best)) {
                bestPriority=priority;
                best=d;
                near=q;
                normal=faceNormal;
                motion=q-(weights.x*a0+weights.y*b0+weights.z*c0);
            }
        }
    }
    collider_plane_store(i,float4(normal,dot(normal,near)+inputs.restOffset));
    if(any(normal!=0)) {
        collider_end_plane_store(i,float4(endNormal,dot(endNormal,near)+inputs.restOffset));
        collider_motion_store(i,motion);
    }
}
