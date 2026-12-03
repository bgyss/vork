// Decode a candidate before reading triangle-only intersection fields.
import hit_geometry;
import vork_constants;
import vork_ray_alpha;
#ifdef VORK_NATIVE_CURVES
import curve_geometry;
#endif
#ifdef VORK_METAL_CURVES
import curve_query;
public typedef MetalCurveQuery SurfaceQuery;
#else
public typedef RayQuery<RAY_FLAG_NONE> SurfaceQuery;
#endif

public bool decode_surface_interval<G:IHitGeometry>(G g, RaytracingAccelerationStructure scene, inout SurfaceQuery query, uint mask,
        RayDesc ray, out RayIntersection candidate, out float candidate_distance,out float2 far_hit) {
    far_hit=float2(ray.TMax,0.);
    candidate=RayIntersection(query.CandidateInstanceIndex(),query.CandidateInstanceID(),query.CandidatePrimitiveIndex(),float2(0.));
    candidate_distance=ray.TMax;
#ifdef VORK_NATIVE_CURVES
    if (query.CandidateType() == CANDIDATE_PROCEDURAL_PRIMITIVE) {
        uint record;
        if (!curve_geometry_record(g, candidate.instance_index, record)) return false;
#ifdef VORK_METAL_CURVES
        let parameter = query.candidate_parameter();
        candidate_distance = ribbon_distance(g, record, query, parameter, ray);
#else
        uint span;
        let crossings = curve_procedural_crossings(g, record, candidate.primitive_index,
            query.CandidateObjectRayOrigin(), query.CandidateObjectRayDirection(), ray.TMin, ray.TMax, span);
        let shape=crossings.first;
        far_hit=float2(crossings.last.distance,crossings.last.parameter);
        let parameter = shape.parameter;
        candidate.primitive_index = span;
        candidate_distance = shape.distance;
#endif
        if (!(candidate_distance < ray.TMax)) return false;
        candidate.barycentrics = float2(-2., parameter);
    } else
#endif
    {
        if (query.CandidateType() != CANDIDATE_NON_OPAQUE_TRIANGLE) return false;
        candidate.barycentrics = query.CandidateTriangleBarycentrics();
        candidate_distance = query.CandidateTriangleRayT();
    }
    return true;
}

public bool decode_surface_candidate<G:IHitGeometry>(G g,RaytracingAccelerationStructure scene,inout SurfaceQuery query,uint mask,
        RayDesc ray,out RayIntersection candidate,out float distance) {
    float2 far_hit;
    return decode_surface_interval(g,scene,query,mask,ray,candidate,distance,far_hit);
}

// Finish a round cone's second interface before asking the AS for a new candidate.
public bool next_surface_crossing<G:IHitGeometry>(G g,RaytracingAccelerationStructure scene,inout SurfaceQuery query,
    uint mask,RayDesc ray,inout float2 pending,inout RayIntersection candidate,out float distance) {
    if(pending.x<ray.TMax) {
        distance=pending.x;candidate.barycentrics.y=pending.y;pending.x=ray.TMax;return true;
    }
    return decode_surface_interval(g,scene,query,mask,ray,candidate,distance,pending);
}
