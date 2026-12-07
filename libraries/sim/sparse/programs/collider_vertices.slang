// Position at the point key becomes the starting pose of the next piece.
// The incoming continuous segment always ends at its separately sampled limit.
struct Inputs { Geometry collider; uint reset_pose; };
void compute(ComputeContext tick, Inputs i) {
    uint id=tick.id.x;
    float3 point=geometry_to_world(i.collider,geometry_POSITION_load(i.collider,id));
    start_store(id,tick.dt>0. ? end_load(id) : point);
    end_store(id,point);
    if(id==0u) {
        motion_store(0,i.reset_pose);
        motion_store(1,0u);
        if(i.reset_pose!=0u) any_jump_atomic_or(0,1u);
    }
}
