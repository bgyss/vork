// Inclusion template: SMOKE_DIMS (int3), SMOKE_CELL (float3 metres),
// SMOKE_ORIGIN (domain minimum, metres). X is contiguous. All grids share dims.
#ifndef SMOKE_GRID_INCLUDED
#define SMOKE_GRID_INCLUDED
uint smoke_index(int3 p) {
    p=clamp(p,int3(0),SMOKE_DIMS-1);
#ifdef SMOKE_SPARSE
    uint key = sparse_tile_key(uint3(p),page_dims);
#ifdef SPARSE_FIXED_DIRECTORY
    uint row = key;
#else
    uint row = page_load(key);
#endif
    return row == 0xffffffffu ? row : row*512u + sparse_tile_offset(uint3(p));
#else
    return uint(p.x+SMOKE_DIMS.x*(p.y+SMOKE_DIMS.y*p.z));
#endif
}
int3 smoke_cell(uint id) {
#ifdef SMOKE_SPARSE
#ifdef SPARSE_FIXED_DIRECTORY
    uint key = id >> 9;
#else
    uint key = keys_load(id >> 9);
#endif
    return int3(sparse_cell_coord(key,id & 511u,page_dims));
#else
    return int3(id%uint(SMOKE_DIMS.x),(id/uint(SMOKE_DIMS.x))%uint(SMOKE_DIMS.y),id/uint(SMOKE_DIMS.x*SMOKE_DIMS.y));
#endif
}
float3 smoke_position(float3 p) {return SMOKE_ORIGIN+(p+.5)*SMOKE_CELL;}
// Cell p owns its negative normal face on each axis.
#ifdef SMOKE_OPEN
#include "sim/sparse/grid.slang"
// Exterior normal velocities use one scalar per high-side face. The last
// interior cell on a line writes its high face. Low faces use the MAC column.
uint smoke_high_slot(int3 p, int axis) {
    return sparse_exterior_slot(uint3(clamp(p,int3(0),SMOKE_DIMS-1)),uint3(SMOKE_DIMS),axis);
}
#endif
uint smoke_flags(int3 p) {
#ifdef SMOKE_COLLIDERS
    if(any(p<0) || any(p>=SMOKE_DIMS)) return 0u;
    uint row=solid_page_load(sparse_tile_key(uint3(p),page_dims));
    if(row!=0xffffffffu) return solid_load(row*512u+sparse_tile_offset(uint3(p)));
#endif
    return 0u;
}
float smoke_aperture(int3 p,int a,bool exterior) {
#ifdef SMOKE_CUT_FACES
    uint row=solid_page_load(sparse_tile_key(uint3(p),page_dims));
    if(row==0xffffffffu) return 1.;
    uint id=row*512u+sparse_tile_offset(uint3(p));
#ifdef SMOKE_OPEN
    if(exterior) return 1.-covered_high_load(id)[a];
#endif
    return 1.-covered_load(id)[a];
#else
    return 1.;
#endif
}
bool smoke_wall(int3 p,int a) {
#ifndef SMOKE_OPEN
    if (p[a]<=0 || p[a]>=SMOKE_DIMS[a]) return true;
#endif
#if defined(SMOKE_SPARSE) && !defined(SPARSE_FIXED_DIRECTORY)
    int3 e=int3(0); e[a]=1;
    return smoke_index(p)==0xffffffffu || smoke_index(p-e)==0xffffffffu;
#else
    return false;
#endif
}
#endif
