struct Inputs { float staticFriction; float dynamicFriction; };
#define SOFT_CONTACT_PATCH
#include "sim/soft/contact_constraint.slang"

// Every boundary element starts at the same elastic iterate. Its trial nodes
// stay private until all elements have resolved their surface constraints.
void compute(ComputeContext ctx, Inputs inputs) {
    if(step_fraction_load(0)==0) return;
    uint patch=ctx.id.x, count=active_contact_count_load(patch);
    if(count==0) return;
    uint start=contact_offsets_load(patch);
    uint4 ids=contact_tet_load(patch);
    float3 p[4],old[4],split[4];
    float4 mass;
    [unroll] for(uint k=0;k<4;++k) {
        p[k]=p_load(ids[k]); old[k]=old_load(ids[k]);
        split[k]=split_shift_load(ids[k]); mass[k]=mass_load(ids[k]);
    }
    for(uint j=0;j<count;++j) {
        uint row=active_contact_rows_load(start+j);
        float4 w=boundary_weights_load(row);
        float3 x=0,previous=0,offset=0;
        float den=0;
        [unroll] for(uint k=0;k<4;++k) {
            x+=w[k]*p[k]; previous+=w[k]*old[k]; offset+=w[k]*split[k];
            den+=w[k]*w[k]*mass[k];
        }
        float3 correction,positional;
        if(den>0 && soft_contact_displacements(row,x,previous,offset,inputs.staticFriction,
                                               inputs.dynamicFriction,correction,positional)) {
            [unroll] for(uint k=0;k<4;++k) {
                float scale=w[k]*mass[k]/den;
                p[k]+=scale*correction;
                split[k]+=scale*positional;
            }
        }
    }
    [unroll] for(uint k=0;k<4;++k) {
        uint corner=4*patch+k;
        float3 shift=p[k]-p_load(ids[k]);
        float3 splitShift=split[k]-split_shift_load(ids[k]);
        patch_shift_store(corner,float4(shift,any(shift!=0)||any(splitShift!=0)?1:0));
        patch_split_store(corner,splitShift);
    }
}
