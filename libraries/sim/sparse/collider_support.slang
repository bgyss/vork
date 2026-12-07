#include "sim/sparse/collider_queries.slang"
// Bin a continuous triangle segment in sparse tile coordinates. A one-tile
// halo covers reconstruction and characteristic stencils on either side.
struct Inputs { float3 origin; float3 cell; };
// Half-open edge ownership makes a ray through a shared edge count once.
// Crossings below the grid enter row zero, so an enclosing shell whose
// triangles are entirely outside the domain still owns its interior.
void bin_interior(float3 a,float3 b,float3 c,bool reset) {
    float area=sparse_edge(b.xy-a.xy,c.xy-a.xy);
    if(area==0.) return;
    uint delta=area>0. ? 1u : 0xffffffffu;
    if(area<0.) {float3 swap=b;b=c;c=swap;area=-area;}
    float2 lo=max(0.,ceil(min(a.xy,min(b.xy,c.xy))-.5));
    float2 hi=min(float2(mask_dims.xy)-1.,floor(max(a.xy,max(b.xy,c.xy))-.5));
    if(any(lo>hi)) return;
    for(uint y=uint(lo.y);y<=uint(hi.y);++y) for(uint x=uint(lo.x);x<=uint(hi.x);++x) {
        float2 p=float2(x,y)+.5;
        float3 w=float3(sparse_edge(b.xy-p,c.xy-p),sparse_edge(c.xy-p,a.xy-p),sparse_edge(a.xy-p,b.xy-p));
        if(!sparse_accepts_edge(w.x,c.xy-b.xy) || !sparse_accepts_edge(w.y,a.xy-c.xy) || !sparse_accepts_edge(w.z,b.xy-a.xy)) continue;
        float z=max(0.,ceil(dot(w,float3(a.z,b.z,c.z))/area-.5));
        if(z<float(mask_dims.z)) {
            uint tile=x+mask_dims.x*(y+mask_dims.y*uint(z));
            if(reset) end_crossings_atomic_add(tile,delta);
            else incoming_crossings_atomic_add(tile,delta);
        }
    }
}
void mark_tiles(uint3 first,uint3 last) {
    for (uint z=first.z;z<=last.z;++z)
        for (uint y=first.y;y<=last.y;++y)
            for (uint x=first.x;x<=last.x;++x)
                mask_atomic_or(x+support_dims.x*(y+support_dims.y*z),1u);
}
void compute(ComputeContext tick, Inputs i) {
    uint3 tri = triangles_load(tick.id.x);
    float3 low = incoming_load(tri.x), high = low;
    float3 post_low=end_load(tri.x),post_high=post_low;
    float travel = 0.;
    for (uint v=0; v<3; ++v) {
        float3 a=start_load(tri[v]), b=incoming_load(tri[v]);
        float3 point=end_load(tri[v]); post_low=min(post_low,point); post_high=max(post_high,point);
        float3 m=midpoint_load(tri[v]);
        low=min(low,min(m,min(a,b)));
        high=max(high,max(m,max(a,b)));
        // Compare equal-duration half-intervals in cell units. A composed
        // curve can leave and return between identical world-space endpoints.
        float half_travel=max(length((m-a)/i.cell),length((b-m)/i.cell));
        travel=max(travel,2.*half_travel);
    }
    float3 tile=8.*i.cell;
    float3 first=max(0.,floor((low-i.origin)/tile)-1.);
    float3 last=min(float3(support_dims)-1.,floor((high-i.origin)/tile)+1.);
    bin_interior((incoming_load(tri.x)-i.origin)/tile,(incoming_load(tri.y)-i.origin)/tile,(incoming_load(tri.z)-i.origin)/tile,false);
    if(motion_load(0)!=0u) {
        bin_interior((end_load(tri.x)-i.origin)/tile,(end_load(tri.y)-i.origin)/tile,(end_load(tri.z)-i.origin)/tile,true);
        float3 post_first=max(0.,floor((post_low-i.origin)/tile)-1.);
        float3 post_last=min(float3(support_dims)-1.,floor((post_high-i.origin)/tile)+1.);
        if(all(post_first<=post_last)) mark_tiles(uint3(post_first),uint3(post_last));
    }
    if (any(first>last)) return;
    if(tick.dt>0.) motion_atomic_max(1,asuint(travel/tick.dt));

    // Only a segment inside the padded domain can constrain this clock.
    // Half a cell in grid space also bounds diagonally moving vertices.
    // Sampled world positions are f32. Equal half-cell intervals can land on
    // opposite sides of an integer after endpoint subtraction. Allow eight
    // float epsilons in the count before rounding up.
    float pieces=2.*travel;
    float roundoff=8.*1.1920929e-7*max(1.,pieces);
    if (pieces>1.+roundoff) {
        // Keep midpoint samples on the refinement lattice. Both halves of
        // a turn retain their prior sample times when either is refined.
        uint required=uint(ceil(min(pieces-roundoff,2147483648.)));
        uint levels=uint(firstbithigh(required-1u))+1u;
        substeps_atomic_max(0,1u<<levels);
        return;
    }
    mark_tiles(uint3(first),uint3(last));
}
