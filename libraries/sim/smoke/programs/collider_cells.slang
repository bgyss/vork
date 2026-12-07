#define SPARSE_BOUNDARY_BVH
#include "sim/sparse/collider_queries.slang"
#include "sim/sparse/cut_face.slang"
#if !defined(SMOKE_RESET_POSE) && !defined(SMOKE_FIXED)
#include "sim/soft/closest.slang"
#endif
struct Inputs {float3 cell;float3 origin;};
// Oriented +x crossings use half-open projected triangle edges. A ray
// through a shared diagonal is owned by exactly one incident triangle.
int crossing(float3 p,float3 a,float3 b,float3 c) {
    a-=p; b-=p; c-=p;
    float det=sparse_edge(b.yz-a.yz,c.yz-a.yz);
    if(det==0.) return 0;
    float side=sign(det);
    float x=sparse_edge(b.yz,c.yz)*side, y=sparse_edge(c.yz,a.yz)*side, z=sparse_edge(a.yz,b.yz)*side;
    if(!sparse_accepts_edge(x,(c.yz-b.yz)*side) || !sparse_accepts_edge(y,(a.yz-c.yz)*side)
        || !sparse_accepts_edge(z,(b.yz-a.yz)*side)) return 0;
    return x*a.x+y*b.x+z*c.x>0. ? int(side) : 0;
}
#if !defined(SMOKE_RESET_POSE) && !defined(SMOKE_FIXED)
// Sample the prescribed velocity once at the covered patch's space-time
// centroid. Closest-point barycentrics extend surface velocity onto the face.
// A convex combination of vertex velocities keeps even a tiny covered patch
// from amplifying velocity through cancellation of the signed area terms.
float patch_speed(float4 patch,float3 q,float3 cell,uint axis,float dt) {
    if(dt<=0.) return 0.;
    uint u=(axis+1u)%3u,v=(axis+2u)%3u;
    float3 centroid=patch.yzw/patch.x;
    float3 sample=q;
    sample[u]+=clamp(centroid.x,-.5,.5)*cell[u];
    sample[v]+=clamp(centroid.y,-.5,.5)*cell[v];
    float t=saturate(centroid.z);
    float3 radius=.5*cell;
    float best=3.402823e38,speed=0.;
    uint next=0u;
    while(next<nodes_count) {
        uint index=next;
        uint3 node=nodes_load(index);
        float3 lo=lower_load(index),hi=upper_load(index);
        float3 gap=max(0.,max(lo-sample,sample-hi));
        bool keep=lo[u]<=q[u]+radius[u] && hi[u]>=q[u]-radius[u] &&
                  lo[v]<=q[v]+radius[v] && hi[v]>=q[v]-radius[v] &&
                  dot(gap,gap)<=best;
        next=keep ? index+1u : node.z;
        if(!keep || next!=node.z) continue;
        for(uint j=node.x;j<node.x+node.y;++j) {
            uint3 tri=triangles_load(order_load(j));
            float3 a0=start_load(tri.x),b0=start_load(tri.y),c0=start_load(tri.z);
            float3 a=incoming_load(tri.x),b=incoming_load(tri.y),c=incoming_load(tri.z);
            lo=min(min(a0,min(b0,c0)),min(a,min(b,c)));
            hi=max(max(a0,max(b0,c0)),max(a,max(b,c)));
            if(lo[u]>q[u]+radius[u] || hi[u]<q[u]-radius[u] ||
               lo[v]>q[v]+radius[v] || hi[v]<q[v]-radius[v]) continue;
            float3 bary;
            float3 delta=cloth_closest(sample,lerp(a0,a,t),lerp(b0,b,t),lerp(c0,c,t),bary)-sample;
            float distance=dot(delta,delta);
            if(distance<best) {
                best=distance;
                speed=dot(bary,float3(a[axis]-a0[axis],b[axis]-b0[axis],c[axis]-c0[axis]));
            }
        }
    }
    return speed/dt;
}
#endif
void compute(ComputeContext tick, Inputs i) {
#ifdef SMOKE_RESET_POSE
    if(any_jump_load(0)==0u) return;
#endif
    uint id=tick.id.x,key=keys_load(id>>9);
    if(mask_load(key)==0u) return;
    uint3 p=sparse_cell_coord(key,id&511u,page_dims);
    float3 centre=i.origin+(float3(p)+.5)*i.cell;
#ifdef SMOKE_JOINT
#ifdef SMOKE_RESET_POSE
    bool joint=true;
#else
    bool joint=motion_load(1)==0u;
#endif
#else
    bool joint=false;
#endif
    int winding=0;
    float4 patches[3]={0.,0.,0.};
#ifdef SMOKE_OPEN
    uint3 shape=shape_load(0);
    float4 patches_high[3]={0.,0.,0.};
#endif
    uint next=0u;
    uint2 range;
    while(sparse_next_boundary_leaf(next,centre,i.cell,range)) {
        for(uint j=range.x;j<range.x+range.y;++j) {
            uint3 tri=triangles_load(order_load(j));
            float3 a=incoming_load(tri.x),b=incoming_load(tri.y),c=incoming_load(tri.z);
            float3 a0=start_load(tri.x),b0=start_load(tri.y),c0=start_load(tri.z);
            winding+=crossing(centre,a,b,c);
            if(joint) continue;
            for(uint axis=0;axis<3;++axis) {
                float3 q=centre;q[axis]-=.5*i.cell[axis];
                patches[axis]+=sparse_swept_face(q,i.cell,axis,a0,b0,c0,a,b,c);
#ifdef SMOKE_OPEN
                if(p[axis]+1u==shape[axis]) {
                    q[axis]+=i.cell[axis];
                    patches_high[axis]+=sparse_swept_face(q,i.cell,axis,a0,b0,c0,a,b,c);
                }
#endif
            }
        }
    }
    uint flags=solid_load(id);
    if(winding!=0) flags|=8u;
    if(joint) {solid_store(id,flags);return;}
    float3 previous=covered_load(id);
    float3 area=abs(float3(patches[0].x,patches[1].x,patches[2].x));
    float3 occupied=min(area,1.-previous);
    float3 total=previous+occupied;
    float3 wall=wall_velocity_load(id);
    for(uint axis=0;axis<3;++axis) {
#if !defined(SMOKE_RESET_POSE) && !defined(SMOKE_FIXED)
        float3 q=centre;q[axis]-=.5*i.cell[axis];
        if(occupied[axis]>0.) wall[axis]+=occupied[axis]*patch_speed(patches[axis],q,i.cell,axis,tick.dt);
#endif
        if(total[axis]>=1.-1e-6) flags|=1u<<axis;
#ifdef SMOKE_OPEN
        if(p[axis]+1u==shape[axis]) {
            float3 outer=covered_high_load(id);
            float take=min(abs(patches_high[axis].x),1.-outer[axis]);
            uint slot=sparse_exterior_slot(p,shape,axis);
            float prior=outer[axis]>0. ? wall_high_load(slot) : 0.;
#if !defined(SMOKE_RESET_POSE) && !defined(SMOKE_FIXED)
            q[axis]+=i.cell[axis];
            if(take>0.) prior+=take*patch_speed(patches_high[axis],q,i.cell,axis,tick.dt);
#endif
            outer[axis]+=take;
            if(outer[axis]>=1.-1e-6) flags|=16u<<axis;
            covered_high_store(id,outer);
            wall_high_store(slot,prior);
        }
#endif
    }
    covered_store(id,total);
    wall_velocity_store(id,wall);
    solid_store(id,flags);
}
