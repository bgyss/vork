// Valid CCD gap and axis without a manifold witness.
static const uint separatedAxis = 5;
float3 rotatePairFeature(float4 rotation, float3 local) {
    float3 t = 2. * cross(rotation.xyz, local);
    return local + rotation.w * t + cross(rotation.xyz, t);
}

// Shape rows follow body order. Only the two current shapes are read when
// an animated primitive overrides its world features. Mesh fans are fixed.
float3 pairVertex(PairPose pose, uint row) {
    if (pose.collider != 0xffffffff && row >= vertex_start_load(pose.collider))
        return pose.centre + rotatePairFeature(pose.rotation, local_vertex_load(row));
    return vertex_load(row);
}
float3 pairFaceNormal(PairPose pose, uint row) {
    if (pose.collider != 0xffffffff && row >= face_start_load(pose.collider))
        return rotatePairFeature(pose.rotation, local_normal_load(row));
    return face_normal_load(row);
}
