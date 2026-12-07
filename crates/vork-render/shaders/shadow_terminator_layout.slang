// Packing and lane access for the geometry shared by triangle hits and ray origins.
struct ShadowTerminatorLayout {
    [ForceInline]
    static float4 pack(float face_height,float far_height,float normal_cone) {
        return float4(face_height,far_height,normal_cone,0.);
    }
    [ForceInline]
    static float face_height(float4 geometry) { return geometry.x; }
    [ForceInline]
    static float far_height(float4 geometry) { return geometry.y; }
    [ForceInline]
    static float normal_cone(float4 geometry) { return geometry.z; }
};
