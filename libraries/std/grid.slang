import vork;
import vork_openpbr_constants;
#ifndef VORK_DENSE_GRIDS_ONLY
#define VORK_DENSE_GRIDS_ONLY 0
#endif
// Read-only NanoVDB accessor, pinned to OpenVDB 13.1 (Apache-2.0).
// Handles address the existing retained material/medium word buffer. A length
// precedes each grid so even a corrupt address cannot read another resource.
#define PNANOVDB_HLSL
#define VORK_FLOAT_GRIDS_ONLY
#define PNANOVDB_BUF_CUSTOM
#define pnanovdb_grid_type_t uint
#define PNANOVDB_GRID_TYPE_GET(grid_typeIn, nameIn) pnanovdb_grid_type_constants[grid_typeIn].nameIn
struct pnanovdb_buf_t { uint base; uint count; };
uint pnanovdb_buf_read_uint32(pnanovdb_buf_t buf, uint offset) {
    return offset/4u<buf.count ? vork_input_word(buf.base+offset/4u) : 0u;
}
uint2 pnanovdb_buf_read_uint64(pnanovdb_buf_t buf, uint offset) {
    return uint2(pnanovdb_buf_read_uint32(buf,offset),pnanovdb_buf_read_uint32(buf,offset+4u));
}
// PNanoVDB defines setters alongside its readers. Grid programs expose no setter.
void pnanovdb_buf_write_uint32(pnanovdb_buf_t buf,uint offset,uint value) {}
void pnanovdb_buf_write_uint64(pnanovdb_buf_t buf,uint offset,uint2 value) {}
#include "pnanovdb.slang"

float3 vork_dense_sample(uint slot, float3 position, uint type) {
        uint3 dims=uint3(vork_input_word(slot+1u),vork_input_word(slot+2u),vork_input_word(slot+3u));
        if (!all(isfinite(position)) || any(abs(position)>1.)) return float3(0.);
        float3 p=(position*.5+.5)*float3(dims)-.5;
        int3 origin=int3(floor(p)); float3 fraction=p-float3(origin);
        float3 result=0.; uint width=type==PNANOVDB_GRID_TYPE_FLOAT ? 1u : 3u;
        for (int z=0;z<2;z++) for (int y=0;y<2;y++) for (int x=0;x<2;x++) {
            int3 cell=clamp(origin+int3(x,y,z),int3(0),int3(dims)-1);
            uint at=slot+6u+uint(cell.x+int(dims.x)*(cell.y+int(dims.y)*cell.z))*width;
            float3 value=width==1u ? float3(asfloat(vork_input_word(at))) : float3(asfloat(vork_input_word(at)),asfloat(vork_input_word(at+1u)),asfloat(vork_input_word(at+2u)));
            float3 w=lerp(1.-fraction,fraction,float3(x,y,z));
            result+=value*w.x*w.y*w.z;
        }
        // The convex interpolant is enclosed by the reduced cell range even
        // after f32 interpolation rounding. Exterior zero is separate.
        return clamp(result,asfloat(vork_input_word(slot+4u)),asfloat(vork_input_word(slot+5u)));
}

float3 vork_grid_endpoint(uint slot, float3 position, uint type) {
#if VORK_DENSE_GRIDS_ONLY
    return vork_dense_sample(slot,position,type);
#else
    // A simulation channel points into this frame's retained NanoVDB payload.
    if (vork_input_word(slot)==SPARSE_GRID_POINTER_TAG) slot += vork_input_word(slot+SPARSE_GRID_POINTER_OFFSET);
    if (vork_input_word(slot)==0xffffffffu) return vork_dense_sample(slot,position,type);
    pnanovdb_buf_t buf={slot+1u,vork_input_word(slot)};
    pnanovdb_grid_handle_t grid={pnanovdb_address_null()};
    let p=pnanovdb_grid_world_to_indexf(buf,grid,position);
    if (!all(isfinite(p)) || any(abs(p)>float3(2147483000.))) return float3(0.);
    int3 origin=int3(floor(p));float3 fraction=p-float3(origin);
    let root=pnanovdb_tree_get_root(buf,pnanovdb_grid_get_tree(buf,grid));
    pnanovdb_readaccessor_t accessor;
    pnanovdb_readaccessor_init(accessor,root);
    float3 result=float3(0.);
    for(int z=0;z<2;z++) for(int y=0;y<2;y++) for(int x=0;x<2;x++) {
        int3 cell=origin+int3(x,y,z);
        let address=pnanovdb_readaccessor_get_value_address(type,buf,accessor,cell);
        float3 value=type==PNANOVDB_GRID_TYPE_FLOAT ? float3(pnanovdb_read_float(buf,address)) : pnanovdb_read_vec3(buf,address);
        float3 w=lerp(1.-fraction,fraction,float3(x,y,z));
        result+=value*w.x*w.y*w.z;
    }
    return result;
#endif
}
#if defined(VORK_VOLUME_MOTION)
// Temporal descriptors reference two immutable grid snapshots and a shared
// shutter record. Each endpoint traces the characteristic in its own field.
float3 vork_motion_grid_sample(uint slot, float3 position, uint type) {
    let left = slot + vork_input_word(slot+TEMPORAL_GRID_LEFT);
    let params = slot + vork_input_word(slot+TEMPORAL_GRID_PARAMS);
    let elapsed = asfloat(vork_input_word(params+TEMPORAL_PARAMS_ELAPSED));
    if (elapsed == 0.) return vork_grid_endpoint(left,position,type);
    let duration = asfloat(vork_input_word(params+TEMPORAL_PARAMS_DURATION));
    let right = slot + vork_input_word(slot+TEMPORAL_GRID_RIGHT);
    let left_velocity = params + vork_input_word(params+TEMPORAL_PARAMS_LEFT_VELOCITY);
    let right_velocity = params + vork_input_word(params+TEMPORAL_PARAMS_RIGHT_VELOCITY);
    let units = params + TEMPORAL_PARAMS_VELOCITY_SCALE;
    let scale = asfloat(uint3(vork_input_word(units),vork_input_word(units+1u),vork_input_word(units+2u)));
    let vl = scale * vork_grid_endpoint(left_velocity,position,PNANOVDB_GRID_TYPE_VEC3F);
    let vr = scale * vork_grid_endpoint(right_velocity,position,PNANOVDB_GRID_TYPE_VEC3F);
    let earlier = vork_grid_endpoint(left,position-vl*elapsed,type);
    let later = vork_grid_endpoint(right,position+vr*(duration-elapsed),type);
    let weight = saturate(elapsed/duration);
    // A convex combination keeps the same range certificate as both grids.
    return clamp(earlier*(1.-weight)+later*weight,min(earlier,later),max(earlier,later));
}

#endif

float3 grid_sample(uint slot,float3 position,uint type) {
#if defined(VORK_VOLUME_MOTION)
    if (vork_input_word(slot)==TEMPORAL_GRID_TAG) return vork_motion_grid_sample(slot,position,type);
#endif
    return vork_grid_endpoint(slot,position,type);
}
// Positions use the medium's coordinate space; the grid's affine map converts
// them to voxel index space. Missing sparse voxels retain the grid background.
// Keep the sparse accessor once per voxel type instead of copying its tree
// traversal into every coefficient/transport call site. The typed boundary
// still lets the accessor specialize its scalar/vector storage layout.
[noinline]
public float sample_grid(FloatGrid grid,float3 position) {
    return grid_sample(vork_slot(grid),position,PNANOVDB_GRID_TYPE_FLOAT).x;
}
[noinline]
public float3 sample_grid(VectorGrid grid,float3 position) {
    return grid_sample(vork_slot(grid),position,PNANOVDB_GRID_TYPE_VEC3F);
}
