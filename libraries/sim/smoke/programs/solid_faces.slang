struct Inputs {};
void compute(ComputeContext tick,Inputs i) {
    uint id=tick.id.x, flags=solid_load(id);
#ifdef SMOKE_REQUIRE_OUTLET
    if ((flags&8u)==0u && flame_load(id)>0.) {
        uint node = region_load(id);
        while (node!=0u) {
            uint parent=region_load(node-1u);
            if (parent==node) { status_atomic_or(0,1u); break; }
            node=parent;
        }
    }
#endif
    if ((flags&8u)!=0u) {
        density_store(id,0.);temperature_store(id,0.);fuel_store(id,0.);flame_store(id,0.);
    }
#ifdef SMOKE_OPEN
    uint3 p=sparse_cell_coord(keys_load(id>>9),id&511u,page_dims);
    float3 outer=covered_high_load(id);
    for(uint a=0;a<3;++a) if(p[a]+1u==shape_load(0)[a] && outer[a]>0.) {
        uint slot=sparse_exterior_slot(p,shape_load(0),a);
        high2_store(slot,(1.-outer[a])*high2_load(slot)+wall_high_load(slot));
    }
#endif
    float3 covered=covered_load(id);
    if(any(covered>0.))
        v2_store(id,(1.-covered)*v2_load(id)+wall_velocity_load(id));
}
