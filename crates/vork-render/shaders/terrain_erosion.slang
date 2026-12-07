import vork_constants;

// All solid and suspended quantities are thicknesses over one cell area.
struct Params {
    uint columns, rows, layers;
    float rain, spacing, repose;
    uint2 tile_extent;
    uint tiles_x;
};
[[vk::binding(0,0)]] ConstantBuffer<Params> p : register(b0);
// Rock change from the initial cell height, loose material, talus, deposition.
[[vk::binding(1,0)]] RWStructuredBuffer<float4> ground : register(u1);
// Water, suspended sediment, suspended talus, flow history.
[[vk::binding(2,0)]] RWStructuredBuffer<float4> fluid : register(u2);
[[vk::binding(3,0)]] RWStructuredBuffer<float4> pipes : register(u3);
[[vk::binding(4,0)]] RWStructuredBuffer<float4> scratch : register(u4);
// Talus sector, two outfluxes, cumulative hydraulic export.
[[vk::binding(5,0)]] RWStructuredBuffer<float4> slide : register(u5);
// The host can represent bed boundaries that collapse in GPU float buffers.
#ifdef TERRAIN_HOST
typedef double BedScalar;
typedef double2 BedPair;
#else
typedef float BedScalar;
typedef float2 BedPair;
#endif
// Initial rock relative to the bake datum and initial bed phase.
[[vk::binding(6,0)]] StructuredBuffer<BedPair> reference : register(t6);
[[vk::binding(7,0)]] StructuredBuffer<BedPair> beds : register(t7);
static const int2 directions[4] = {int2(-1,0),int2(1,0),int2(0,-1),int2(0,1)};
bool inside(int2 q) { return all(q>=int2(0)) && all(q<int2(int(p.columns),int(p.rows))); }
uint index(int2 q) { return uint(q.y)*p.columns+uint(q.x); }
float surface_drop(uint i, uint j) {
    return (float(reference[i].x) - float(reference[j].x)) +
           (ground[i].x - ground[j].x) + (ground[i].y - ground[j].y);
}
int2 cell(uint3 id) {
    if (id.z == 0u) return int2(id.xy);
    return int2(id.xy + uint2(id.z % p.tiles_x, id.z / p.tiles_x) * p.tile_extent);
}
float ratio(float x,float y) { if (y>0.) { return clamp(x/y,0.,1.); } return 0.; }
BedScalar integral(BedScalar y, uint source_axis) {
    let end=beds[p.layers][source_axis];
    let cycle=floor(y/end);
    let phase=y-cycle*end;
    uint low=0u; uint high=p.layers;
    // Each step at least halves the width of a 32-bit interval, rounding up.
    for (uint step=0u; step<REG_U32_SEARCH_STEPS && high-low>1u; ++step) {
        let middle=low+(high-low)/2u;
        if (beds[middle][source_axis]<=phase) { low=middle; } else { high=middle; }
    }
    let a=beds[low]; let b=beds[low+1u]; let target_axis=1u-source_axis;
    return cycle*beds[p.layers][target_axis]+lerp(a[target_axis],b[target_axis],(phase-a[source_axis])/(b[source_axis]-a[source_axis]));
}
float cut(uint i,float work) {
    if (work<=0. || p.layers==0u) return work;
    BedScalar y=reference[i].y+BedScalar(ground[i].x);
    y-=floor(y/beds[p.layers].x)*beds[p.layers].x;
    // Resolve cuts within their current bed without subtracting large coordinates.
    uint low=0u, high=p.layers;
    for (uint step=0u; step<REG_U32_SEARCH_STEPS && high-low>1u; ++step) {
        uint middle=low+(high-low)/2u;
        if (beds[middle].x<y) low=middle;
        else high=middle;
    }
    if (y==0.) { y=beds[p.layers].x; low=p.layers-1u; }
    BedPair layer=beds[low+1u]-beds[low];
    BedScalar resistance=layer.y/layer.x;
    BedScalar remaining=y-beds[low].x;
    BedScalar available=remaining*resistance;
    let requested=BedScalar(work);
    if (requested<=available) return float(requested/resistance);
    return float(remaining+max(BedScalar(0),beds[low].x-integral(beds[low].y-(requested-available),1u)));
}
[numthreads(8,8,1)]
void outflux(uint3 id : SV_DispatchThreadID) {
    let q=cell(id); if (!inside(q)) { return; } let i=index(q);
    let water=fluid[i].x+p.rain;
    let dt=min(1.,0.4*p.spacing/sqrt(9.81*max(water,0.001)));
    float4 f=float4(0.); float slope=0.;
    for(uint d=0u;d<4u;d++) {
        let t=q+directions[d];
        if (inside(t)) {
            let j=index(t);
            let grade_drop=surface_drop(i,j);
            let head=grade_drop+(fluid[i].x-fluid[j].x);
            f[d]=max(0.,0.85*pipes[i][d]+dt*dt*9.81*water*head/(4.*p.spacing*p.spacing));
            slope=max(slope,grade_drop/p.spacing);
        } else { f[d]=0.25*water; }
    }
    f*=min(1.,0.8*water/max(dot(f,float4(1.)),1e-20));
    pipes[i]=f; scratch[i]=float4(water,slope,0.,0.);
}
[numthreads(8,8,1)]
void exchange(uint3 id : SV_DispatchThreadID) {
    let q=cell(id); if (!inside(q)) { return; } let i=index(q);
    float4 g=ground[i]; float4 f=fluid[i]; let water=scratch[i].x;
    let outgoing=dot(pipes[i],float4(1.));
    let capacity=0.35*outgoing*min(scratch[i].y,2.);
    let settle=0.24*max(0.,f.y-capacity);
    let entrain=min(0.5,0.22*max(0.,capacity-f.y));
    let loose=min(g.y,entrain); let lower=g.x-cut(i,0.35*(entrain-loose));
    let rock=g.x-lower;
    let debris=loose*ratio(g.z,g.y)-settle*ratio(f.z,f.y);
    ground[i]=float4(lower,g.yzw+float3(settle-loose,-debris,settle));
    fluid[i]=float4(water,f.y+loose+rock-settle,f.z+debris,f.w+outgoing);
    scratch[i]=float4(fluid[i].yz/max(water,1e-20),0.,0.);
}
[numthreads(8,8,1)]
void gather(uint3 id : SV_DispatchThreadID) {
    let q=cell(id); if (!inside(q)) { return; } let i=index(q);
    float4 f=fluid[i]; let outgoing=dot(pipes[i],float4(1.));
    float3 change=-outgoing*float3(1.,scratch[i].xy);
    float exported=0.;
    for(uint d=0u;d<4u;d++) {
        let t=q+directions[d];
        if (inside(t)) {
            let j=index(t); change+=pipes[j][d^1u]*float3(1.,scratch[j].xy);
        } else { exported+=pipes[i][d]*scratch[i].x; }
    }
    f=float4(max(float3(0.),f.xyz+change),f.w); f.x*=0.94;
    fluid[i]=f; slide[i].w+=exported;
}
// Test repose in the tangent plane of each triangular facet. Axis-only
// differences underestimate the physical slope by sqrt(2) on diagonals.
static const int2 ring[8] = {
    int2(1,0),int2(1,1),int2(0,1),int2(-1,1),
    int2(-1,0),int2(-1,-1),int2(0,-1),int2(1,-1)};
[numthreads(8,8,1)]
void weather(uint3 id : SV_DispatchThreadID) {
    let q=cell(id); if (!inside(q)) { return; } let i=index(q);
    float grades[8];
    for(uint k=0u;k<8u;k++) {
        let t=q+ring[k];
        grades[k]=-1e20;
        if (inside(t)) {
            grades[k]=surface_drop(i,index(t))/(p.spacing*((k&1u)!=0u ? sqrt(2.) : 1.));
        }
    }
    float best=p.repose;
    uint first=0u;
    float split=0.;
    for(uint k=0u;k<8u;k++) {
        let next=(k+1u)&7u;
        let diagonal_first=(k&1u)!=0u;
        let a=grades[diagonal_first ? next : k];
        let b=grades[diagonal_first ? k : next];
        let tangent=b*sqrt(2.)-a;
        float slope=a; float share=0.;
        if (b>a) { slope=b; share=1.; }
        if (tangent>0. && tangent<a) {
            slope=length(float2(a,tangent));
            share=tangent/a;
        }
        if (slope>best) { best=slope; first=k; split=diagonal_first ? 1.-share : share; }
    }
    let demand=0.32*p.spacing*(best-p.repose);
    let g=ground[i]; let lower=g.x-cut(i,0.25*max(0.,demand-g.y));
    let weathered=g.x-lower;
    let movable=min(demand,g.y+weathered);
    slide[i].xyz=float3(float(first),movable*(1.-split),movable*split);
    scratch[i]=float4(ratio(g.z+weathered,g.y+weathered),weathered,lower,0.);
}
[numthreads(8,8,1)]
void slump(uint3 id : SV_DispatchThreadID) {
    let q=cell(id); if (!inside(q)) { return; } let i=index(q);
    let flux=slide[i];
    float2 transfer=-(flux.y+flux.z)*float2(1.,scratch[i].x);
    for(uint k=0u;k<8u;k++) {
        let t=q-ring[k]; if (inside(t)) {
            let j=index(t); let f=slide[j]; let first=uint(f.x);
            let incoming=(k==first ? f.y : 0.)+(k==((first+1u)&7u) ? f.z : 0.);
            transfer+=incoming*float2(1.,scratch[j].x);
        }
    }
    let w=scratch[i].y;
    float4 g=ground[i];
    ground[i]=float4(scratch[i].z,g.yz+float2(w)+transfer,g.w);
}
