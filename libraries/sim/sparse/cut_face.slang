// Signed area and first moments on a unit MAC face. Project the portion
// of each oriented triangle behind the sampling plane. Entries and exits
// cancel outside the solid cross-section for quantities defined on the face.
#ifndef VORK_SPARSE_CUT_FACE
#define VORK_SPARSE_CUT_FACE
float3 sparse_cut_face(float3 q,float3 cell,uint axis,float3 a,float3 b,float3 c) {
    uint u=(axis+1u)%3u,v=(axis+2u)%3u;
    a=(a-q)/cell; b=(b-q)/cell; c=(c-q)/cell;
    if (min(a[axis],min(b[axis],c[axis]))>0.
        || max(a[u],max(b[u],c[u]))<-.5 || min(a[u],min(b[u],c[u]))>.5
        || max(a[v],max(b[v],c[v]))<-.5 || min(a[v],min(b[v],c[v]))>.5) return 0.;
    float3 poly[9], next[9];
    poly[0]=float3(a[u],a[v],a[axis]);
    poly[1]=float3(b[u],b[v],b[axis]);
    poly[2]=float3(c[u],c[v],c[axis]);
    uint count=3u;
    for(uint plane=0u; plane<5u; ++plane) {
        uint component=plane==0u ? 2u : (plane-1u)/2u;
        float sign=(plane==0u || (plane&1u)==0u) ? 1. : -1.;
        float limit=plane==0u ? 0. : .5;
        uint n=0u;
        float3 previous=poly[count-1u];
        float d0=sign*previous[component]-limit;
        for(uint i=0u;i<count;++i) {
            float3 current=poly[i];
            float d1=sign*current[component]-limit;
            if((d0<0. && d1>0.) || (d0>0. && d1<0.)) {
                next[n++]=lerp(previous,current,d0/(d0-d1));
            }
            if(d1<=0.) next[n++]=current;
            previous=current; d0=d1;
        }
        if(n<3u) return 0.;
        count=n;
        for(uint i=0u;i<n;++i) poly[i]=next[i];
    }
    float3 integral=0.;
    for(uint i=1u;i+1u<count;++i) {
        float2 p=poly[i].xy-poly[0].xy,r=poly[i+1u].xy-poly[0].xy;
        float area=.5*(p.y*r.x-p.x*r.y);
        integral+=area*float3(1.,(poly[0].xy+poly[i].xy+poly[i+1u].xy)/3.);
    }
    return integral;
}
// Integrate separately on each side of a clipping event. A thin moving
// slab can enter and leave the face between the usual quadrature points.
// The quadrature nodes lie strictly inside each interval, so a triangle
// coincident with the face at an isolated instant contributes no duration.
float4 sparse_swept_face(float3 q,float3 cell,uint axis,float3 a0,float3 b0,float3 c0,
                         float3 a,float3 b,float3 c) {
    if(all(a0==a) && all(b0==b) && all(c0==c)) {
        float3 patch=sparse_cut_face(q,cell,axis,a,b,c);
        return float4(patch,.5*patch.x);
    }
    uint u=(axis+1u)%3u,v=(axis+2u)%3u;
    float3 lo=min(min(a,a0),min(min(b,b0),min(c,c0)));
    float3 hi=max(max(a,a0),max(max(b,b0),max(c,c0)));
    if(lo[axis]>q[axis] || lo[u]>q[u]+.5*cell[u] || hi[u]<q[u]-.5*cell[u]
        || lo[v]>q[v]+.5*cell[v] || hi[v]<q[v]-.5*cell[v]) return 0.;
    float cuts[17];
    cuts[0]=0.;cuts[1]=1.;
    uint count=2u;
    for(uint vertex=0u;vertex<3u;++vertex) {
        float3 start=vertex==0u?a0:(vertex==1u?b0:c0);
        float3 end=vertex==0u?a:(vertex==1u?b:c);
        for(uint plane=0u;plane<5u;++plane) {
            uint k=plane==0u?axis:(plane<=2u?u:v);
            float level=q[k]+(plane==0u?0.:((plane&1u)!=0u?-.5:.5))*cell[k];
            if(level<=min(start[k],end[k]) || level>=max(start[k],end[k])) continue;
            float t=(level-start[k])/(end[k]-start[k]);
            uint at=count;
            while(at>0u && cuts[at-1u]>t) {cuts[at]=cuts[at-1u];--at;}
            cuts[at]=t;++count;
        }
    }
    float4 integral=0.;
    for(uint part=1u;part<count;++part) {
        float width=cuts[part]-cuts[part-1u];
        if(width<=0.) continue;
        for(uint point=0u;point<2u;++point) {
            float t=cuts[part-1u]+width*(point==0u?.2113248654:.7886751346);
            float3 patch=sparse_cut_face(q,cell,axis,lerp(a0,a,t),lerp(b0,b,t),lerp(c0,c,t));
            integral+=.5*width*float4(patch,t*patch.x);
        }
    }
    return integral;
}
#endif
