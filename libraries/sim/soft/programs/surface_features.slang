struct Inputs { Geometry collider; uint first; float restOffset; float staticFriction; float dynamicFriction; };
#include "sim/soft/closest.slang"
#define SOFT_FEATURE_ROW
#include "sim/soft/contact_constraint.slang"


struct TrianglePair {
    float3 shell[3], collider[3], previousShell[3], previousCollider[3];
    float3 outward;
    float gap;
    float3 normal;
    uint support;
    bool separatedAtStart;
    float prefixEnd,suffixStart;
};

// A direction that separates every vertex pair at both endpoints separates
// their entire linear trajectories. Prefer such a plane to changing the side
// of a thin collider. Among planes available at the start, maximize end gap.
void consider_axis(inout TrianglePair pair,float3 direction,float separation) {
    float norm2=dot(direction,direction);
    if(norm2==0) return;
    float3 axis=direction*rsqrt(norm2);
    for(uint signIndex=0;signIndex<2;signIndex++,axis=-axis) {
        float gap=3.402823e38,previousGap=3.402823e38;
        uint support=0;
        for(uint i=0;i<3;i++) {
            for(uint j=0;j<3;j++) {
                previousGap=min(previousGap,dot(pair.previousShell[i]-pair.previousCollider[j],axis));
                float distance=dot(pair.shell[i]-pair.collider[j],axis);
                if(distance<gap) {gap=distance;support=j;}
            }
        }
        bool separated=previousGap>=0;
        // The winding selects the free side for an initially coincident face.
        if(previousGap==0 && dot(axis,pair.outward)<0) continue;
        // The minimum of the linearly interpolated vertex gaps is concave.
        // The chord between its endpoint minima certifies a clear interval.
        // Different axes may cover takeoff and landing in a near miss.
        if((previousGap>separation && gap<separation) ||
           (previousGap<separation && gap>separation)) {
            float t=(previousGap-separation)/(previousGap-gap);
            if(previousGap>separation) pair.prefixEnd=max(pair.prefixEnd,t);
            else pair.suffixStart=min(pair.suffixStart,t);
        }
        if((separated && !pair.separatedAtStart) || (separated==pair.separatedAtStart && gap>pair.gap)) {
            pair.separatedAtStart=separated;
            pair.gap=gap;
            pair.normal=axis;
            pair.support=support;
        }
    }
}
bool clear_pair(TrianglePair pair,float separation) {
    return (pair.separatedAtStart && pair.gap>=separation) || pair.prefixEnd>pair.suffixStart;
}
void triangle_axes(inout TrianglePair pair,float3 x[3],float3 a[3],float separation) {
    float3 face=cross(a[1]-a[0],a[2]-a[0]);
    float3 shellFace=cross(x[1]-x[0],x[2]-x[0]);
    consider_axis(pair,face,separation);
    if(clear_pair(pair,separation)) return;
    consider_axis(pair,shellFace,separation);
    for(uint i=0;i<3;i++) {
        if(clear_pair(pair,separation)) return;
        float3 edge=a[(i+1)%3]-a[i];
        // In-plane edge normals distinguish disjoint coplanar triangles.
        consider_axis(pair,cross(face,edge),separation);
        consider_axis(pair,cross(shellFace,x[(i+1)%3]-x[i]),separation);
        for(uint j=0;j<3;j++) consider_axis(pair,cross(edge,x[(j+1)%3]-x[j]),separation);
    }
}
void separate_triangle(uint3 ids,float3 old[3],float3 cur[3],float3 prev[3],Inputs inputs) {
    TrianglePair pair;
    pair.gap=-3.402823e38; pair.normal=0; pair.support=0; pair.separatedAtStart=false;
    pair.prefixEnd=0; pair.suffixStart=1;
    pair.outward=cross(prev[1]-prev[0],prev[2]-prev[0]);
    float3 x[3];
    for(uint k=0;k<3;k++) {
        x[k]=p_load(ids[k]);
        pair.shell[k]=x[k]; pair.previousShell[k]=old[k];
        pair.collider[k]=cur[k]; pair.previousCollider[k]=prev[k];
    }
    triangle_axes(pair,x,cur,inputs.restOffset);
    if(!clear_pair(pair,inputs.restOffset)) triangle_axes(pair,old,prev,inputs.restOffset);
    if(clear_pair(pair,inputs.restOffset) || pair.gap>=inputs.restOffset || all(pair.normal==0)) return;
    float4 plane=float4(pair.normal,dot(cur[pair.support],pair.normal)+inputs.restOffset);
    for(uint k=0;k<3;k++) {
        uint id=ids[k];
        float3 split=split_shift_load(id),w,correction,positional;
        float3 q=cloth_closest(x[k],cur[0],cur[1],cur[2],w);
        float3 motion=q-(w.x*prev[0]+w.y*prev[1]+w.z*prev[2]);
        if(contact_displacements(plane,0,motion,x[k],old[k],split,inputs.staticFriction,
                                 inputs.dynamicFriction,correction,positional)) {
            p_store(id,x[k]+correction);
            split_shift_store(id,split+positional);
        }
    }
}
void compute(ComputeContext ctx,Inputs inputs) {
    uint3 ids=membrane_load(surface_features_order_load(inputs.first+ctx.id.x));
    float3 old[3];
    float3 lo=3.402823e38,hi=-lo;
    for(uint k=0;k<3;k++) {
        old[k]=old_load(ids[k]);
        float3 x=p_load(ids[k]);
        lo=min(lo,min(old[k],x)); hi=max(hi,max(old[k],x));
    }
    lo-=max(0.0,inputs.restOffset); hi+=max(0.0,inputs.restOffset);
    uint faces=geometry_triangle_count(inputs.collider);
    uint chunk=faces==0?0:(faces-1)/64+1;
    uint node=1;
    while(node!=0) {
        uint begin=0,end=faces;
        if(faces>8) {
            bool overlap=all(lo<=collider_hi_load(node))&&all(collider_lo_load(node)<=hi);
            if(overlap && node<64){node*=2;continue;}
            begin=node>=64?(node-64)*chunk:0;
            end=overlap?min(faces,begin+chunk):begin;
            while((node&1)!=0)node>>=1;
            node=node==0?0:node+1;
        } else node=0;
        for(uint f=begin;f<end;f++) {
            uint3 tri=geometry_triangle_load(inputs.collider,f);
            float3 prev[3],cur[3];
            for(uint k=0;k<3;k++) {
                prev[k]=previous_collider_position_load(tri[k]);
                cur[k]=collider_position_load(tri[k]);
            }
            separate_triangle(ids,old,cur,prev,inputs);
        }
    }
}
