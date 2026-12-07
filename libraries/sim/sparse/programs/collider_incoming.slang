// On a jump the incoming endpoint is sampled at the exact left limit.
struct Inputs { Geometry collider; };
void compute(ComputeContext tick, Inputs i) {
    incoming_store(tick.id.x,geometry_to_world(i.collider,geometry_POSITION_load(i.collider,tick.id.x)));
}
