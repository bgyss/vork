// The raster mesh and the offline export use the same frame at each ring.
public struct CurveFrame {
    public float3 tangent, axis;
};

public float3 curve_span_tangent(float3 diff, float3 fallback) {
    return dot(diff,diff)>1e-30 ? normalize(diff)
        : (dot(fallback,fallback)>1e-30 ? normalize(fallback) : float3(0.,1.,0.));
}

public float3 curve_joint_tangent(float3 incoming, float3 outgoing, float3 span_tangent, bool joint) {
    let before=dot(incoming,incoming)>1e-30 ? normalize(incoming) : float3(0.);
    let after=dot(outgoing,outgoing)>1e-30 ? normalize(outgoing) : float3(0.);
    let bisector=before+after;
    if (dot(bisector,bisector)>1e-12) return normalize(bisector);
    if (dot(after,after)>0.) return after;
    // Two collapsed spans provide no direction shared by both sides.
    return joint ? float3(0.,1.,0.) : span_tangent;
}

public CurveFrame curve_frame(float3 tangent) {
    let sign_z=tangent.z>=0. ? 1. : -1.;
    let k=-1./(sign_z+tangent.z);
    let axis=float3(tangent.x*tangent.y*k,sign_z+tangent.y*tangent.y*k,-tangent.y);
    return CurveFrame(tangent,axis);
}
