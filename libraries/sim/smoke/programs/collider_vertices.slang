struct Inputs { Geometry collider; uint reset_pose; };
void compute(ComputeContext tick, Inputs i) {
    uint id=tick.id.x;
    float3 position=geometry_to_world(i.collider,geometry_POSITION_load(i.collider,id));
    start_store(id,tick.dt>0. && i.reset_pose==0u ? end_load(id) : position);
    end_store(id,position);
}
