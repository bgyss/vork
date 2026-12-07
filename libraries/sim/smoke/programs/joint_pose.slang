// Publish the evaluated positions and refitted bounds to the joint face pass.
struct Inputs {uint first; uint root; uint owner;};
void compute(ComputeContext tick,Inputs i) {
    uint v=tick.id.x;
    if(v<incoming_count) {
        pose_store(i.first+v,incoming_load(v));
        post_store(i.first+v,end_load(v));
    }
    if(v<lower_count) {
        bounds_store(2u*(i.root+v),lower_load(v));
        bounds_store(2u*(i.root+v)+1u,upper_load(v));
    }
    if(v==0u) moving_store(i.owner,motion_load(1));
}
