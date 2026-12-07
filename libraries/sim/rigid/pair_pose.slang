// Dynamic members already store their component-local pose. Override only
// the prescribed member when its shared world pose is at another time.
struct PairPose {
    uint collider;
    float3 centre;
    float4 rotation;
};

PairPose samplePairPose(uint a, uint b, float tickDuration) {
    PairPose pose = {0xffffffff, float3(0.), float4(0.)};
#ifndef RIGID_WORLD_FEATURES_ONLY
    if (inverse_mass_load(b) != 0. || local_left_load(a) == remaining_load(0)) return pose;
    float3 v = velocity_load(b), w = angular_velocity_load(b);
    if (!any(v != 0.) && !any(w != 0.)) return pose;
    pose.collider = b;
    float elapsed = tickDuration - local_left_load(a);
    pose.centre = start_position_load(b) + elapsed * v;
    float4 q = start_rotation_load(b);
    float speed = length(w), halfAngle = 0.5 * elapsed * speed;
    float3 axis = w * (halfAngle > 1e-5 ? sin(halfAngle) / speed : 0.5 * elapsed);
    float c = cos(halfAngle);
    pose.rotation = normalize(float4(c*q.xyz + q.w*axis + cross(axis,q.xyz),
                                     c*q.w - dot(axis,q.xyz)));
#endif
    return pose;
}

float3 pairCentre(PairPose pose, uint body) {
    return body == pose.collider ? pose.centre : position_load(body);
}
float4 pairRotation(PairPose pose, uint body) {
    return body == pose.collider ? pose.rotation : rotation_load(body);
}
