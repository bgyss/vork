// Rows of a render geometry group refer back to stable solver IDs. The
// instance transform must rotate about the original authored mesh pivot.
struct Inputs {};
void compute(ComputeContext ctx, Inputs inputs) {
    uint row = ctx.id.x;
    uint body = piece_load(row);
    float4 q = rotation_load(body);
    float3 local = local_centre_load(body);
    float3 t = 2 * cross(q.xyz, local);
    float3 centre = position_load(body);
    instance_translation_store(row, centre - (local + q.w * t + cross(q.xyz, t)));
    instance_rotation_store(row, q);
    instance_id_store(row, body);
    instance_position_store(row, centre);
    instance_velocity_store(row, velocity_load(body));
    instance_turn_store(row, turn_load(body));
}
