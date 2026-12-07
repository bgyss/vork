#include "sim/smoke/grid.slang"
// Red/black SOR; a complete dispatch barrier is required between colours.
// Pressure stores dt*p/rho. The Neumann box has a constant nullspace, which
// need not be pinned: projection uses only differences. The RHS sums to zero
// because it is formed from the same wall fluxes as projection.
void smoke_pressure(ComputeContext ctx,int colour,float relaxation) {
    uint id=ctx.id.x;int3 p=smoke_cell(id);
#ifndef SMOKE_CUT_FACES
    if((smoke_flags(p)&8u)!=0) return;
#endif
#ifndef SPARSE_CELL_COLOUR
    if(((p.x+p.y+p.z)&1)!=colour)return;
#endif
    float sum=0.,diagonal=0.;
    for(int a=0;a<3;a++) {
        int3 e=int3(0);e[a]=1;float w=1./(SMOKE_CELL[a]*SMOKE_CELL[a]);
        float lowWeight=w*smoke_aperture(p,a,false);
        float highWeight=w*(p[a]+1==SMOKE_DIMS[a] ? smoke_aperture(p,a,true) : smoke_aperture(p+e,a,false));
#ifdef SMOKE_OPEN
        // Ambient pressure lives on the boundary face, half a cell away.
        if (p[a] == 0 && (smoke_flags(p)&(1u<<a))==0u) diagonal += 2.*lowWeight;
        if (p[a] + 1 == SMOKE_DIMS[a] && (smoke_flags(p)&(16u<<a))==0u) diagonal += 2.*highWeight;
#endif
#if defined(SMOKE_SPARSE_PRESSURE) && defined(SPARSE_FIXED_DIRECTORY)
        // In a complete directory the adjacent row is a fixed coarse stride.
        // Crossing its face also wraps the local coordinate from seven to zero.
        uint3 coarseStride = uint3(1u,page_dims.x,page_dims.x*page_dims.y);
        uint stride = 1u << (3u * uint(a));
        uint local = (id >> (3u * uint(a))) & 7u;
        uint across = coarseStride[a]*512u - 7u*stride;
        if (p[a] > 0 && (smoke_flags(p)&(1u<<a))==0u) {
            sum += lowWeight * pressure_load(id - (local == 0u ? across : stride)); diagonal += lowWeight;
        }
        if (p[a]+1 < SMOKE_DIMS[a] && (smoke_flags(p+e)&(1u<<a))==0u) {
            sum += highWeight * pressure_load(id + (local == 7u ? across : stride)); diagonal += highWeight;
        }
#elif defined(SMOKE_SPARSE_PRESSURE)
        uint slot = (id >> 9) * 6u + 2u * uint(a);
        uint local = (id >> (3u * uint(a))) & 7u;
        uint low = sparse_face_index(id,uint(a),false,local == 0u ? neighbours_load(slot) : 0u);
        uint high = sparse_face_index(id,uint(a),true,local == 7u ? neighbours_load(slot+1u) : 0u);
#ifndef SPARSE_COMPLETE_TILES
        if (p[a]+1 >= SMOKE_DIMS[a]) high = 0xffffffffu;
#endif
        if (low != 0xffffffffu && (smoke_flags(p)&(1u<<a))==0u) {
            sum += lowWeight * pressure_load(low); diagonal += lowWeight;
        }
        if (high != 0xffffffffu && (smoke_flags(p+e)&(1u<<a))==0u) {
            sum += highWeight * pressure_load(high); diagonal += highWeight;
        }
#else
        if(p[a]>0 && !smoke_wall(p,a) && (smoke_flags(p)&(1u<<a))==0){sum+=lowWeight*pressure_load(smoke_index(p-e));diagonal+=lowWeight;}
        if(p[a]+1<SMOKE_DIMS[a] && !smoke_wall(p+e,a) && (smoke_flags(p+e)&(1u<<a))==0){sum+=highWeight*pressure_load(smoke_index(p+e));diagonal+=highWeight;}
#endif
    }
    if (diagonal == 0.) return;
    pressure_store(id,lerp(pressure_load(id),(sum-rhs_load(id))/diagonal,relaxation));
}
