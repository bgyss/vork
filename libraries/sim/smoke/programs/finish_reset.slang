struct Inputs {};
void compute(ComputeContext tick,Inputs i) {
    if(any_jump_load(0)==0u) return;
    uint id=tick.id.x,flags=solid_load(id);
    bool was_inside=(flags&256u)!=0u, sealed=(flags&512u)!=0u;
    bool inside=(flags&8u)!=0u;
    if(inside && !was_inside && sealed) outlet_status_atomic_or(0,2u);
    if(inside || was_inside) {
        density_store(id,0.); temperature_store(id,0.); fuel_store(id,0.); flame_store(id,0.);
    }
    solid_store(id,flags&255u);
}
